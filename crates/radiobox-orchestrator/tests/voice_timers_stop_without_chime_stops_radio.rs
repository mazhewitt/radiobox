//! voice-timers: "Hey Jarvis, stop" with no chime ringing and radio playing.
//! The wake phrase is stripped on the `source = wakeword` `/listen` path, the
//! bare "stop" left over is claimed by the playback regex (no model call),
//! the chime override is skipped, the existing playback-stop path runs
//! (resolver `/stop`), and a running timer is left untouched.

mod http_common;

use axum::body::Body;
use axum::http::{Request, StatusCode, Uri};
use axum::routing::post;
use axum::Json;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const TRANSCRIPT: &str = "Hey Jarvis, stop.";

/// Resolver stub (the playing radio) that records every request path and
/// answers from the generated contracts.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let router = axum::Router::new().fallback(move |uri: Uri| {
        let recorded = recorded.clone();
        async move {
            recorded.lock().unwrap().push(uri.path().to_string());
            match uri.path() {
                "/stop" => Json(contract("state/stopped")),
                "/state" => Json(contract("state/playing-live")),
                _ => Json(json!({})),
            }
        }
    });
    (spawn_server(router).await, calls)
}

/// Satellite stub that counts chime start/stop requests.
async fn spawn_counting_satellite() -> (TestServer, Arc<AtomicUsize>) {
    let chime_calls = Arc::new(AtomicUsize::new(0));
    let (a, b) = (chime_calls.clone(), chime_calls.clone());
    let router = axum::Router::new()
        .route(
            "/chime/start",
            post(move || {
                let a = a.clone();
                async move {
                    a.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "completed": true }))
                }
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let b = b.clone();
                async move {
                    b.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "stopped": true }))
                }
            }),
        )
        .fallback(|| async { Json(json!({})) });
    (spawn_server(router).await, chime_calls)
}

/// Ollama stub that counts every request, so the test can prove no LLM call.
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let router = axum::Router::new().fallback(move || {
        let counted = counted.clone();
        async move {
            counted.fetch_add(1, Ordering::SeqCst);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({})))
        }
    });
    (spawn_server(router).await, calls)
}

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: TRANSCRIPT.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

// spec: voice-timers/stop-with-no-chime-stops-the-radio-as-today
#[tokio::test]
async fn stop_with_no_chime_dispatches_playback_stop_and_leaves_timer_untouched() {
    let _guard = env_guard();
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (resolver, resolver_calls) = spawn_recording_resolver().await;
    let (satellite, chime_calls) = spawn_counting_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.satellite_url = satellite.base_url.clone();
    cfg.asr_url = spawn_asr_stub().await;
    let state = ServerState::new(cfg).expect("server state");

    // Radio (BBC) is playing, a timer is running, no chime is ringing.
    state.playback.switch_provider(Provider::Bbc).await;
    state.timer_service.set(Duration::from_secs(600), None);
    let before = state.timer_service.snapshot();
    assert_eq!(before.len(), 1);
    assert!(!state.chime.is_active(), "no chime may be playing");
    let ollama_before = ollama_calls.load(Ordering::SeqCst);

    let boundary = "radiobox-stop-no-chime";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nwakeword\r\n\
         --{boundary}--\r\n"
    );
    let request = Request::builder()
        .method("POST")
        .uri("/listen")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap();
    let response = router(state.clone()).oneshot(request).await.expect("listen");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let body: Value = serde_json::from_slice(&bytes).expect("parse json");
    match previous_ollama {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
    assert_eq!(status, StatusCode::OK, "{body}");

    // The bare "stop" left after the wake strip is claimed by the playback
    // regex as playback_control(action="stop"), with no LLM call.
    assert_eq!(body["tool"], Value::String("playback_control".into()), "{body}");
    assert_eq!(body["result"]["action"], Value::String("stop".into()), "{body}");
    assert_eq!(
        ollama_calls.load(Ordering::SeqCst),
        ollama_before,
        "the bare stop must not reach the model"
    );

    // Chime override skipped; the existing playback-stop path ran.
    assert_ne!(body["tool"], Value::String("silence_chime".into()), "{body}");
    assert_eq!(chime_calls.load(Ordering::SeqCst), 0, "no chime start/stop");
    assert!(
        resolver_calls.lock().unwrap().iter().any(|p| p == "/stop"),
        "resolver /stop dispatched: {:?}",
        resolver_calls.lock().unwrap()
    );

    assert_eq!(body["result"]["playback"]["state"], Value::String("stopped".into()), "{body}");

    // Timer state unaffected.
    let after = state.timer_service.snapshot();
    assert_eq!(after.len(), 1, "the running timer survives the stop");
    assert_eq!(before[0].id, after[0].id);
    assert_eq!(before[0].duration, after[0].duration);
    assert_eq!(before[0].started_at, after[0].started_at);
    assert_eq!(before[0].paused_at, after[0].paused_at);
}
