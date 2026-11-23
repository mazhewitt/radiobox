//! `continued-conversation`: a successful turn whose skill asked for no
//! follow-up opens no window and ends the listen window, so the box goes
//! back to wake-listening.
//!
//! Runs the real wake cycle at the HTTP boundary — `/listening/start` then
//! `/listen` carrying the minted `listen_token` — over a contract-backed
//! resolver stub and a stub ASR. Ollama is unreachable, so the turn is
//! routed by the deterministic `stop` claim alone.

mod http_common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::conversation::Phase;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

async fn spawn_contract_resolver() -> TestServer {
    let router = Router::new().fallback(move |_method: Method, uri: Uri| async move {
        let body = match uri.path() {
            "/pause" => contract("state/paused"),
            "/unpause" => contract("unpause/playing"),
            "/stop" => contract("state/stopped"),
            "/state" => contract("state/playing-live"),
            _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
        };
        (StatusCode::OK, Json(body)).into_response()
    });
    spawn_server(router).await
}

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

/// Pins `OLLAMA_BASE_URL` to an unreachable address for the test's life.
struct OllamaUnreachable {
    previous: Option<String>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl OllamaUnreachable {
    fn pin() -> Self {
        let guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        Self {
            previous,
            _guard: guard,
        }
    }
}

impl Drop for OllamaUnreachable {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("parse json")
}

fn post(uri: &str, content_type: Option<String>, body: Body) -> Request<Body> {
    let mut builder = Request::builder().method("POST").uri(uri);
    if let Some(ct) = content_type {
        builder = builder.header("content-type", ct);
    }
    builder.body(body).unwrap()
}

// spec: continued-conversation/a-successful-turn-does-not-open-a-follow-up-window
#[tokio::test]
async fn a_successful_turn_without_a_follow_up_request_opens_no_window_and_ends_the_listen() {
    let _ollama = OllamaUnreachable::pin();
    let resolver = spawn_contract_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = spawn_asr_stub("stop").await;
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    // Wake: a listen window is open.
    let response = app
        .clone()
        .oneshot(post("/listening/start", None, Body::empty()))
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);
    let token = body_json(response).await["result"]["listen_token"]
        .as_u64()
        .expect("listen_token");
    assert_eq!(state.conversation.current().await, Some(token), "precondition");

    let boundary = "radiobox-cc-success";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nwakeword\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"listen_token\"\r\n\r\n{token}\r\n\
         --{boundary}--\r\n"
    );
    let response = app
        .clone()
        .oneshot(post(
            "/listen",
            Some(format!("multipart/form-data; boundary={boundary}")),
            Body::from(body),
        ))
        .await
        .expect("listen");
    let status = response.status();
    let body = body_json(response).await;

    // WHEN: the turn resolved successfully, and the skill asked for no
    // follow-up window.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert!(body["result"].get("follow_up").is_none(), "{body}");

    // THEN: no follow-up window opens.
    assert!(
        matches!(state.conversation.phase().await, Phase::Idle),
        "phase after a successful turn: {:?}",
        state.conversation.phase().await
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
    assert!(state.conversation.pending().await.is_none());
    assert!(state.conversation.deadline().await.is_none());

    // AND: the listen window ended — back to wake-listening.
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");
}
