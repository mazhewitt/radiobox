//! speech-understanding: a timer phrase the timer skill's regex claims is
//! dispatched on `/listen` as `start_timer` with the regex-parsed duration,
//! and Gemma (Ollama) is never called to convert the duration.

mod http_common;

use axum::body::{to_bytes, Bytes};
use axum::http::StatusCode;
use axum::Router;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const UTTERANCE: &str = "set a 10 minute timer";

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: UTTERANCE.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

/// Ollama stub that records every request path and answers 500.
async fn spawn_recording_ollama() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let tracked = calls.clone();
    let router = Router::new().fallback(move |uri: axum::http::Uri, _body: Bytes| {
        let tracked = tracked.clone();
        async move {
            tracked.lock().unwrap().push(uri.path().to_string());
            StatusCode::INTERNAL_SERVER_ERROR
        }
    });
    (spawn_server(router).await, calls)
}

// spec: speech-understanding/timer-phrases-match-the-regex
#[tokio::test]
async fn listen_timer_phrase_dispatches_start_timer_600_without_calling_gemma() {
    let _guard = env_guard();
    let (ollama, ollama_calls) = spawn_recording_ollama().await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.asr_url = spawn_asr_stub().await;
    cfg.timer_state_path = tmp.path().join("timers.json");
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    let response = app
        .oneshot(multipart_listen_request(
            "su-timer-regex",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json body");

    match previous {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }

    assert_eq!(status, StatusCode::OK, "{json}");
    // THEN start_timer is dispatched with duration_secs=600 directly.
    assert_eq!(json["tool"], json!("start_timer"), "{json}");
    assert_eq!(json["result"]["command"], json!("start_timer"), "{json}");
    assert_eq!(json["result"]["duration_secs"], json!(600), "{json}");
    let snapshot = state.timer_service.snapshot();
    assert_eq!(snapshot.len(), 1, "one timer armed");
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["timer-set-10-minutes".to_string()],
    );
    // AND gemma is never called to convert "10 minute" to seconds.
    assert!(
        ollama_calls.lock().unwrap().is_empty(),
        "no LLM call; got {:?}",
        ollama_calls.lock().unwrap()
    );
}
