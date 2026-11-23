//! `speech-understanding` ASR-first dispatch scenarios, proven through the
//! real `/listen` handler: an in-process tonic ASR
//! stub supplies the transcript, an Ollama stub counts every `/api/chat`
//! call (so "gemma is skipped" is observed, not assumed), a resolver stub
//! records every path, and a satellite stub rings a chime until stopped.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

struct StubAsr {
    transcript: &'static str,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

/// Ollama stub that counts every `/api/chat` call and answers with empty
/// prose.
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(_body): Json<Value>| {
            let counted = counted.clone();
            async move {
                counted.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "message": { "role": "assistant", "content": "" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    ))
    .await;
    (server, calls)
}

/// Resolver stub that records the path of every request it receives;
/// `/stop` answers with the generated `state/stopped` contract, every other
/// path (duck/restore, opaque to the orchestrator) with `{}`.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let router = Router::new().fallback(move |uri: axum::http::Uri| {
        let recorded = recorded.clone();
        async move {
            recorded.lock().unwrap().push(uri.path().to_string());
            if uri.path() == "/stop" {
                Json(contract("state/stopped"))
            } else {
                Json(json!({}))
            }
        }
    });
    (spawn_server(router).await, calls)
}

/// Satellite stub whose `/chime/start` rings until `/chime/stop`, counting
/// both.
async fn spawn_ringing_satellite() -> (TestServer, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let stops = Arc::new(AtomicUsize::new(0));
    let notify = Arc::new(tokio::sync::Notify::new());
    let (s, n1) = (starts.clone(), notify.clone());
    let (t, n2) = (stops.clone(), notify.clone());
    let router = Router::new()
        .route(
            "/chime/start",
            post(move || {
                let (s, n) = (s.clone(), n1.clone());
                async move {
                    let stopped = n.notified();
                    tokio::pin!(stopped);
                    stopped.as_mut().enable();
                    s.fetch_add(1, Ordering::SeqCst);
                    let _ = tokio::time::timeout(Duration::from_secs(10), stopped).await;
                    Json(json!({ "completed": false, "interrupted": true, "played_ms": 1 }))
                }
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let (t, n) = (t.clone(), n2.clone());
                async move {
                    t.fetch_add(1, Ordering::SeqCst);
                    n.notify_waiters();
                    Json(json!({ "stopped": true }))
                }
            }),
        )
        .fallback(|| async { Json(json!({})) });
    (spawn_server(router).await, starts, stops)
}

async fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let started = Instant::now();
    while !cond() {
        assert!(started.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn post_listen(app: Router) -> Value {
    let response = app
        .oneshot(multipart_listen_request(
            "rb-asr-first",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.expect("listen body");
    serde_json::from_slice(&bytes).expect("listen JSON")
}

fn restore_ollama(previous: Option<String>) {
    match previous {
        Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
}

// spec: speech-understanding/bare-stop-via-asr-first-dispatch
#[tokio::test]
async fn listen_bare_stop_takes_the_playback_stop_path_and_the_chime_override() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let asr_url = spawn_asr_stub("stop").await;

    // No chime: the existing playback-stop path reaches the resolver's /stop.
    let (resolver, resolver_calls) = spawn_recording_resolver().await;
    let (satellite, _starts, stops) = spawn_ringing_satellite().await;
    let mut cfg = test_config();
    cfg.asr_url = asr_url.clone();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.satellite_url = satellite.base_url.clone();
    let body = post_listen(router(ServerState::new(cfg).expect("server state"))).await;
    assert_eq!(body["tool"], Value::String("playback_control".into()), "{body}");
    assert!(
        resolver_calls.lock().unwrap().iter().any(|p| p == "/stop"),
        "playback-stop path calls resolver /stop: {:?}",
        resolver_calls.lock().unwrap()
    );
    assert_eq!(stops.load(Ordering::SeqCst), 0, "no chime to silence");

    // A chime is ringing: the chime-context override silences it instead.
    let (resolver, resolver_calls) = spawn_recording_resolver().await;
    let (satellite, starts, stops) = spawn_ringing_satellite().await;
    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    state.chime.fire();
    wait_until("chime ringing", || starts.load(Ordering::SeqCst) == 1).await;
    assert!(state.chime.is_active(), "chime must be active before the stop");

    let body = post_listen(router(state.clone())).await;
    restore_ollama(previous);
    assert_eq!(body["tool"], Value::String("silence_chime".into()), "{body}");
    assert_eq!(stops.load(Ordering::SeqCst), 1, "satellite /chime/stop POSTed once");
    assert!(
        !resolver_calls.lock().unwrap().iter().any(|p| p == "/stop"),
        "chime override must not stop the radio: {:?}",
        resolver_calls.lock().unwrap()
    );
    assert_eq!(ollama_calls.load(Ordering::SeqCst), 0, "bare stop is regex-matched, not LLM-resolved");
}
