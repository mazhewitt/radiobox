//! skill-routing: a seek the LLM aggregator asks for reaches the seek
//! dispatch.
//!
//! The aggregator prompt and the `playback_control` tool schema tell the
//! model to answer "rewind" / "go back a bit" with `action: "seek_relative"`
//! and a signed `delta_s` (0 when no amount was spoken). Until 2026-11-23 the
//! voice tool-call parser had no case for that action, so every such turn
//! ended in an internal error instead of the "by how much?" refusal or the
//! seek. Found by test-gap lanes run 3 (unit C102).

mod http_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

/// Ollama stub answering every `/api/chat` with one `playback_control` tool
/// call carrying `arguments`, and counting the chat calls it serves.
async fn spawn_aggregator_stub(arguments: Value) -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let args = Arc::new(arguments);
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let args = args.clone();
                counter.fetch_add(1, Ordering::SeqCst);
                async move {
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": { "name": "playback_control", "arguments": *args }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(app).await, calls)
}

/// POST `/say "rewind"` against an aggregator that answers with `arguments`.
async fn say_rewind(arguments: Value) -> (StatusCode, Value, usize) {
    let (ollama, calls) = spawn_aggregator_stub(arguments).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let state = ServerState::new(test_config()).expect("server state");
    let (status, body) = post_say_text(router(state), "rewind").await;
    (status, body, calls.load(Ordering::SeqCst))
}

fn assert_missing_amount_refusal(status: StatusCode, body: &Value, llm_calls: usize) {
    // The regex did not claim: the answer came from the LLM.
    assert!(llm_calls > 0, "bare 'rewind' must fall through to the LLM: {body}");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert_eq!(body["result"]["action"], json!("seek_relative"), "{body}");
    assert_eq!(body["result"]["status"], json!("missing_amount"), "{body}");
}

// spec: skill-routing/bare-rewind-does-not-claim-falls-through-to-aggregator
#[tokio::test]
async fn bare_rewind_reaches_the_aggregator_and_its_zero_seek_gets_the_missing_amount_refusal() {
    let _guard = env_guard();
    let (status, body, llm_calls) = say_rewind(json!({
        "action": "seek_relative", "delta_s": 0, "heard_text": "rewind"
    }))
    .await;
    assert_missing_amount_refusal(status, &body, llm_calls);
}

// spec: skill-routing/bare-rewind-does-not-claim-falls-through-to-aggregator
#[tokio::test]
async fn an_aggregator_seek_with_no_delta_gets_the_missing_amount_refusal() {
    let _guard = env_guard();
    let (status, body, llm_calls) = say_rewind(json!({
        "action": "seek_relative", "heard_text": "rewind"
    }))
    .await;
    assert_missing_amount_refusal(status, &body, llm_calls);
}
