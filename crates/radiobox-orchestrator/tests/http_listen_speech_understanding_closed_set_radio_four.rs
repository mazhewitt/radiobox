//! `speech-understanding`: a closed-set transcript ("play radio four") is
//! dispatched by a skill regex straight to `play_live_radio` through the
//! real `/listen` handler, with an in-process tonic ASR stub supplying the
//! transcript and an Ollama stub counting every `/api/chat` call so "gemma
//! is skipped" is observed, not assumed.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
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

// spec: speech-understanding/asr-transcript-matches-a-closed-set-pattern-gemma-is-skipped
#[tokio::test]
async fn listen_play_radio_four_is_regex_dispatched_to_play_live_radio_without_gemma() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub("play radio four").await;

    let response = router(ServerState::new(cfg).expect("server state"))
        .oneshot(multipart_listen_request(
            "rb-closed-set",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    match previous {
        Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.expect("listen body");
    let body: Value = serde_json::from_slice(&bytes).expect("listen JSON");

    assert_eq!(body["tool"], Value::String("play_live_radio".into()), "{body}");
    assert_eq!(
        body["result"]["station_id"],
        Value::String("bbc_radio_fourfm".into()),
        "{body}"
    );
    assert_eq!(
        ollama_calls.load(Ordering::SeqCst),
        0,
        "closed-set transcript is regex-matched, gemma is never called"
    );
}
