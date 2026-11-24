//! `speech-understanding`: a wakeword-captured "stop" (ASR transcript still
//! carrying the wake phrase) posted to `/listen` with source `wakeword`
//! while the resolver is playing has the wake phrase stripped and resolves
//! to the same `playback_control` `stop` command as CLI audio saying "stop".

mod http_common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// The production default `RADIOBOX_WAKE_PHRASE_STRIP_REGEX`.
const PROD_WAKE_STRIP_REGEX: &str = r"(\b(hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+|^\s*-?\s*j\w+[,.!?\s\-]+|^\s*-?\s*now\s+this\s+is[,.!?\s\-]+";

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

/// Resolver stub reporting `playing`, logging each call as `"METHOD /path"`.
async fn spawn_playing_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let router = Router::new().fallback(move |method: Method, uri: Uri| {
        let log = l.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("{method} {path}"));
            let body = match path.as_str() {
                "/state" => contract("state/playing-live"),
                "/pause" => contract("state/paused"),
                "/stop" => contract("state/stopped"),
                _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            };
            (StatusCode::OK, Json(body)).into_response()
        }
    });
    (spawn_server(router).await, log)
}

/// Ollama stub recording every `/api/chat` body, answering empty prose.
async fn spawn_recording_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(body);
                Json(json!({
                    "message": { "role": "assistant", "content": "" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    ))
    .await;
    (server, bodies)
}

struct Turn {
    status: StatusCode,
    body: Value,
    resolver_calls: Vec<String>,
    llm_calls: usize,
}

async fn run_turn(transcript: &'static str, source: &str) -> Turn {
    let (ollama, bodies) = spawn_recording_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let (resolver, log) = spawn_playing_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.wake_phrase_strip_regex = PROD_WAKE_STRIP_REGEX.to_string();
    let state = ServerState::new(cfg).expect("server state");

    let boundary = "radiobox-wakeword-stop";
    let wav = pcm16k_wav(32_044);
    let response = router(state)
        .oneshot(multipart_listen_request_bytes(
            boundary,
            &wav,
            Some(source),
            None,
            None,
            None,
        ))
        .await
        .expect("listen");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let body: Value = serde_json::from_slice(&bytes).expect("parse json");
    let resolver_calls = log.lock().unwrap().clone();
    let llm_calls = bodies.lock().unwrap().len();
    Turn { status, body, resolver_calls, llm_calls }
}

// spec: speech-understanding/wakeword-captured-stop-audio-resolves-to-the-same-command
#[tokio::test]
async fn wakeword_stop_with_wake_phrase_resolves_like_cli_stop() {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();

    let wake = run_turn("hey jarvis, stop", "wakeword").await;
    let cli = run_turn("stop", "cli").await;

    for (name, turn) in [("wakeword", &wake), ("cli", &cli)] {
        assert_eq!(turn.status, StatusCode::OK, "{name}: {}", turn.body);
        assert_eq!(turn.body["tool"], json!("playback_control"), "{name}: {}", turn.body);
        assert_eq!(turn.body["result"]["action"], json!("stop"), "{name}: {}", turn.body);
        assert!(
            turn.resolver_calls.iter().any(|c| c == "POST /stop"),
            "{name}: resolver stopped: {:?}",
            turn.resolver_calls
        );
        assert_eq!(turn.llm_calls, 0, "{name}: stop is claimed before any LLM call");
    }
    // Wake phrase stripped: the remaining transcript is "stop".
    assert_eq!(wake.body["result"]["heard_text"], json!("stop"), "{}", wake.body);
    // Same command either way.
    assert_eq!(wake.body["tool"], cli.body["tool"]);
    assert_eq!(wake.body["result"]["action"], cli.body["result"]["action"]);

    match prev_ollama {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
}
