//! `/say` "how long left" with a timer at 245 s remaining: the orchestrator
//! humanises the remaining time to "4 minutes and 5 seconds", speaks it via
//! Piper `/speak` (never a canned WAV), and when Piper fails the envelope
//! carries the TTS diagnostic while the timer query itself still succeeds.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

// 245 s plus sub-second slack: remaining is truncated to whole seconds, so the
// slack absorbs the time between arming the timer and answering the query.
const REMAINING: Duration = Duration::from_millis(245_900);

/// Piper stub whose `/speak` captures the text and answers 500.
async fn spawn_piper_failing_capturing_text() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tracked = texts.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                let text = body
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                tracked.lock().expect("piper text capture lock").push(text);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "success": false, "error": "piper exploded" })),
                )
            }
        }),
    );
    (spawn_server(router).await, texts)
}

async fn query_how_long_left(piper_url: &str) -> (StatusCode, Value, Arc<Mutex<SatelliteCannedCalls>>) {
    let ollama =
        spawn_ollama_returning_tool("query_timer", json!({ "heard_text": "how long left" })).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (sat, sat_calls) = spawn_canned_satellite().await;
    let state = ServerState::new(config_with_tts_satellite(piper_url, &sat.base_url))
        .expect("server state");
    state.timer_service.set(REMAINING, None);
    let (status, json) = post_say_text(router(state.clone()), "how long left").await;
    (status, json, sat_calls)
}

// spec: spoken-response/how-long-left-query-uses-piper
#[tokio::test]
async fn how_long_left_speaks_humanised_remaining_via_piper() {
    let _guard = env_guard();
    let (piper, texts) = spawn_piper_capturing_text().await;
    let (status, json, sat_calls) = query_how_long_left(&piper.base_url).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ok"], Value::Bool(true), "envelope: {json}");
    assert_eq!(json["tool"], Value::String("query_timer".into()));
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "the remaining time is never canned"
    );
    assert_eq!(
        texts.lock().unwrap().clone(),
        vec!["4 minutes and 5 seconds remaining.".to_string()],
        "Piper must be asked to speak the humanised duration"
    );
    assert_eq!(json["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(json["result"]["tts"]["success"], Value::Bool(true), "envelope: {json}");
}

// spec: spoken-response/how-long-left-query-uses-piper
#[tokio::test]
async fn how_long_left_piper_failure_keeps_query_successful_with_tts_diagnostic() {
    let _guard = env_guard();
    let (piper, texts) = spawn_piper_failing_capturing_text().await;
    let (status, json, _sat_calls) = query_how_long_left(&piper.base_url).await;

    assert_eq!(status, StatusCode::OK, "envelope: {json}");
    assert_eq!(json["ok"], Value::Bool(true), "envelope: {json}");
    assert_eq!(json["tool"], Value::String("query_timer".into()));
    assert_eq!(
        texts.lock().unwrap().clone(),
        vec!["4 minutes and 5 seconds remaining.".to_string()]
    );
    assert_eq!(json["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(json["result"]["tts"]["success"], Value::Bool(false), "envelope: {json}");
    assert!(
        json["result"]["tts"]["error"].is_object(),
        "TTS diagnostic missing: {json}"
    );
}
