//! weather-forecast: the weather skill's prose-composition call to Gemma
//! (`ollama::chat_text`) is a POST to Ollama's native `/api/chat`, carries
//! no `tools` / `tool_choice`, sets `think: false`, and its reply is read
//! from `message.content`.
//!
//! The Ollama stub tells the prose call apart from tool selection by its
//! payload, not by the presence of `tools` (that would assume the very
//! thing under test): the prose call's user message is the JSON forecast
//! payload, while tool selection carries the utterance. Any request to a
//! path other than `/api/chat` is recorded so a move to another endpoint
//! shows up.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::{Method, Uri};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const PROSE: &str = "In Küsnacht today, sunny spells and a high of 18 degrees.";

#[derive(Default)]
struct Captured {
    prose_bodies: Vec<Value>,
    other_requests: Vec<String>,
}

fn is_prose_call(body: &Value) -> bool {
    body["messages"]
        .as_array()
        .and_then(|m| m.last())
        .and_then(|m| m["content"].as_str())
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .map(|v| v.is_object())
        .unwrap_or(false)
}

async fn spawn_capturing_ollama_stub() -> (TestServer, Arc<Mutex<Captured>>) {
    let captured = Arc::new(Mutex::new(Captured::default()));
    let on_chat = captured.clone();
    let on_other = captured.clone();
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let captured = on_chat.clone();
                async move {
                    if is_prose_call(&body) {
                        captured.lock().unwrap().prose_bodies.push(body);
                        Json(json!({
                            "message": { "role": "assistant", "content": PROSE },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    } else {
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "function": {
                                        "name": "weather_query",
                                        "arguments": {
                                            "horizon": "today",
                                            "heard_text": "what's the weather"
                                        }
                                    }
                                }]
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    }
                }
            }),
        )
        .fallback(move |method: Method, uri: Uri| {
            let captured = on_other.clone();
            async move {
                captured
                    .lock()
                    .unwrap()
                    .other_requests
                    .push(format!("{method} {uri}"));
                (axum::http::StatusCode::NOT_FOUND, "no such route")
            }
        });
    (spawn_server(router).await, captured)
}

// spec: weather-forecast/the-prose-call-carries-no-tools
#[tokio::test]
async fn weather_prose_call_posts_native_api_chat_without_tools_and_think_false() {
    let _guard = env_guard();
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, captured) = spawn_capturing_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");

    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let (_status, body) = post_say_text(router(state), "what's the weather today").await;

    std::env::remove_var("OLLAMA_BASE_URL");
    std::env::remove_var("RADIOBOX_WEATHER_NOW_HHMM");

    assert_eq!(body["tool"], json!("weather_query"), "body: {body}");

    let c = captured.lock().unwrap();
    // THEN: POST to the native /api/chat endpoint (and nowhere else).
    assert!(
        c.other_requests.is_empty(),
        "unexpected Ollama requests: {:?}",
        c.other_requests
    );
    assert_eq!(c.prose_bodies.len(), 1, "exactly one prose call on /api/chat");
    let prose = &c.prose_bodies[0];

    // AND: no tools, no tool_choice.
    assert!(prose.get("tools").is_none(), "prose call sent tools: {prose}");
    assert!(
        prose.get("tool_choice").is_none(),
        "prose call sent tool_choice: {prose}"
    );
    // AND: think is false.
    assert_eq!(prose["think"], json!(false), "prose body: {prose}");

    // AND: the reply is consumed as message.content and spoken.
    assert_eq!(body["result"]["spoken"], json!(PROSE), "body: {body}");
}
