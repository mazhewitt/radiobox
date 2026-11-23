//! wake-word-loop: the orchestrator half of the wake-word-only re-prompt.
//!
//! Window 1 dispatched the bare wake phrase (its trailing decay latched the
//! VAD), so the transcript strips to empty. The short-circuit must play the
//! boop on the satellite exactly once, keep the listen window held, and tell
//! the satellite to open its after-boop window. The satellite half lives in
//! `satellite/tests/test_wake_word_loop.py`.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// Stub gRPC ASR service returning a fixed transcript.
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
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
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

// spec: wake-word-loop/a-wake-word-only-utterance-whose-trailing-decay-crosses-the-boundary-dispatches-and-the-orchestrator-s-boop-re-prompts-for-the-command
#[tokio::test]
async fn wake_phrase_only_dispatch_plays_one_boop_and_holds_the_window_for_the_reprompt() {
    let _guard = env_guard();
    let asr_url = spawn_asr_stub("hey jarvis!").await;
    let (satellite, calls) = spawn_canned_satellite().await;

    let mut config = test_config();
    config.asr_url = asr_url;
    // The satellite client is a no-op under dry_run; the boop must reach the stub.
    config.dry_run = false;
    config.satellite_url = satellite.base_url.clone();

    let state = ServerState::new(config).expect("server state");
    let token = state.conversation.start(&state).await;

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-wake-only-1",
            "RIFFfakeWAVE",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let body: Value = serde_json::from_slice(&body).expect("json");

    assert_eq!(
        calls.lock().expect("canned calls lock").play_canned,
        vec!["boop".to_string()],
        "the empty-command short-circuit plays exactly one boop"
    );
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["result"]["stripped_empty"], json!(true));
    assert_eq!(body["result"]["expecting_reprompt"], json!(true));
    assert_eq!(
        state.conversation.current().await,
        Some(token),
        "the listen window (and the duck) stays held for the after-boop window"
    );
}
