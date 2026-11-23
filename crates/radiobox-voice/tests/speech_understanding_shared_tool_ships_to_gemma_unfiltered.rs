//! The voice bridge ships the shared schema union to Gemma as-is: whatever
//! tool definitions `radiobox_common::skill_prompts::default_intent_tools`
//! carries reach the model's `tools` array, with no per-bridge list to keep
//! in step. Tools without an MCP handler (weather, timers, ...) ship too, so
//! a new shared definition needs no further voice-side wiring.

use axum::{extract::State, routing::post, Json, Router};
use radiobox_voice::types::{Input, VoiceConfig};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type Captured = Arc<Mutex<Vec<Value>>>;

async fn capturing_ollama() -> (String, Captured) {
    let captured: Captured = Arc::new(Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new()
        .route(
            "/api/chat",
            post(|State(seen): State<Captured>, Json(body): Json<Value>| async move {
                seen.lock().unwrap().push(body["tools"].clone());
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "tool_calls": [{"function": {
                            "name": "playback_control",
                            "arguments": {"action": "stop", "heard_text": "stop"}
                        }}]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        )
        .with_state(captured.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), captured)
}

// spec: speech-understanding/adding-a-tool-surfaces-in-both-places-automatically
#[tokio::test]
async fn voice_bridge_ships_every_shared_schema_tool_to_gemma() {
    let (base_url, captured) = capturing_ollama().await;
    let cfg = VoiceConfig {
        ollama_base_url: base_url,
        model: "stub".to_string(),
        keep_alive: "0".to_string(),
        request_timeout_secs: 10,
    };

    radiobox_voice::intent(Input::text("stop"), &cfg)
        .await
        .expect("stub model answers playback_control(stop)");

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 1, "one chat request to the model");
    let shared = radiobox_common::skill_prompts::default_intent_tools();
    assert_eq!(
        requests[0],
        Value::Array(shared),
        "the tools sent to Gemma must be the shared union, unfiltered and in order"
    );

    // Tools the MCP surface does not handle still reach the model: the voice
    // bridge applies no list of its own.
    let sent: Vec<&str> = requests[0]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("tool name"))
        .collect();
    assert!(
        sent.contains(&"weather_query"),
        "an unhandled shared tool must ship to Gemma too: {sent:?}"
    );
}
