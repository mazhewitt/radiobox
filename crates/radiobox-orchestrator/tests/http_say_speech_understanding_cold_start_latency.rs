//! `speech-understanding` cold-start latency, proven through the real `/say`
//! handler: the first `/api/chat` call to the Ollama stub pays a simulated
//! model-load delay (later calls answer at once), the transcript is one no
//! regex claims so the aggregator LLM must be called, and the `voice.intent`
//! span is captured through radiobox_common's `test-support` hook.

mod http_common;

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Ollama stub whose FIRST `/api/chat` call sleeps for `cold_load` (the model
/// loading after Ollama starts) and every call answers with a `now_playing`
/// tool call.
async fn spawn_cold_ollama(cold_load: Duration) -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(_body): Json<Value>| {
            let counted = counted.clone();
            async move {
                if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                    tokio::time::sleep(cold_load).await;
                }
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "tool_calls": [{
                            "function": {
                                "name": "now_playing",
                                "arguments": { "heard_text": "tell me what's currently playing" }
                            }
                        }]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    ))
    .await;
    (server, calls)
}

// spec: speech-understanding/cold-start-latency-is-reported-not-silently-tolerated
#[tokio::test]
async fn say_first_command_after_cold_ollama_succeeds_and_logs_the_cold_load_duration() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let cold_load = Duration::from_millis(400);
    let (ollama, ollama_calls) = spawn_cold_ollama(cold_load).await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let app = router(ServerState::new(test_config()).expect("server state"));
    test_capture_start();
    let (status, body) = post_say_text(app, "tell me what's currently playing").await;
    let lines = test_capture_take();
    match previous {
        Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }

    // The command still succeeds despite the cold model load.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], Value::Bool(true), "{body}");
    assert_eq!(body["tool"], Value::String("now_playing".into()), "{body}");
    assert_eq!(ollama_calls.load(Ordering::SeqCst), 1, "the turn paid the cold call");

    // The system logs how long that cold LLM call took.
    let intent: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["stage"] == "voice.intent")
        .collect();
    assert_eq!(intent.len(), 1, "one voice.intent span for the turn: {lines:?}");
    assert_eq!(intent[0]["ok"], Value::Bool(true), "{}", intent[0]);
    let dur_ms = intent[0]["dur_ms"].as_u64().expect("voice.intent carries dur_ms");
    assert!(
        dur_ms >= cold_load.as_millis() as u64,
        "logged intent duration {dur_ms} ms must include the {cold_load:?} cold load"
    );
}
