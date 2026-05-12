//! `/say` end-to-end tests for the timer skill (start, cancel, extend,
//! query) plus the `stop_everything` shortcut and the
//! `RADIOBOX_TIMERS_ENABLED=false` feature flag.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

#[tokio::test]
async fn say_start_timer_dispatches_and_returns_canned_ack() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "set a 10 minute timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(json["result"]["command"], Value::String("start_timer".into()));
    assert_eq!(json["result"]["duration_secs"], json!(600));
    assert_eq!(
        json["result"]["canned_ack"],
        Value::String("timer-set-10-minutes.wav".into())
    );
    assert!(json["result"]["timer_id"].is_string());
    assert!(state.timer_service.snapshot().is_some());
}

#[tokio::test]
async fn say_start_timer_unusual_duration_falls_back_to_piper_phrase() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 7, "heard_text": "set a 7 second timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let app = router(ServerState::new(test_config()).expect("server state"));
    let (status, json) = post_say_text(app, "set a 7 second timer").await;
    assert_eq!(status, StatusCode::OK);
    assert!(json["result"]["canned_ack"].is_null());
    let phrase = json["result"]["tts_fallback_phrase"].as_str().unwrap();
    assert!(phrase.starts_with("Timer set for "), "got phrase: {phrase}");
}

#[tokio::test]
async fn say_cancel_timer_clears_running_timer() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "cancel_timer",
        json!({ "heard_text": "cancel the timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    state.timer_service.set(std::time::Duration::from_secs(60));
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "cancel the timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("cancel_timer".into()));
    assert_eq!(
        json["result"]["canned_ack"],
        Value::String("timer-cancelled.wav".into())
    );
    assert_eq!(json["result"]["had_timer"], Value::Bool(true));
    assert!(state.timer_service.snapshot().is_none());
}

#[tokio::test]
async fn say_cancel_timer_with_no_timer_returns_no_timer_ack() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "cancel_timer",
        json!({ "heard_text": "cancel the timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let app = router(ServerState::new(test_config()).expect("server state"));
    let (status, json) = post_say_text(app, "cancel the timer").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["result"]["had_timer"], Value::Bool(false));
    assert_eq!(
        json["result"]["canned_ack"],
        Value::String("no-timer-running.wav".into())
    );
}

#[tokio::test]
async fn say_extend_timer_appends_to_running_timer() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "extend_timer",
        json!({ "delta_secs": 300, "heard_text": "add 5 minutes" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    state.timer_service.set(std::time::Duration::from_secs(600));
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "add 5 minutes").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("extend_timer".into()));
    assert_eq!(
        json["result"]["canned_ack"],
        Value::String("added-5-minutes.wav".into())
    );
    assert_eq!(json["result"]["had_timer"], Value::Bool(true));
    assert_eq!(
        state.timer_service.snapshot().unwrap().duration,
        std::time::Duration::from_secs(900)
    );
}

#[tokio::test]
async fn say_query_timer_returns_piper_phrase_with_remaining() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "query_timer",
        json!({ "heard_text": "how long left" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    state.timer_service.set(std::time::Duration::from_secs(245));
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "how long left").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("query_timer".into()));
    assert!(json["result"]["canned_ack"].is_null());
    let phrase = json["result"]["tts_fallback_phrase"].as_str().unwrap();
    assert!(phrase.contains("remaining"), "got phrase: {phrase}");
}

#[tokio::test]
async fn say_stop_everything_cancels_running_timer() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "stop_everything",
        json!({ "heard_text": "stop everything" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    state.timer_service.set(std::time::Duration::from_secs(60));
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "stop everything").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("stop_everything".into()));
    assert_eq!(json["result"]["cancelled_timer"], Value::Bool(true));
    assert_eq!(
        json["result"]["canned_ack"],
        Value::String("stopped-everything.wav".into())
    );
    assert!(state.timer_service.snapshot().is_none());
}

/// voice-timers §8.2 — RADIOBOX_TIMERS_ENABLED=false short-circuits all
/// seven timer tools without touching TimerService / chime / resolver.
#[tokio::test]
async fn say_start_timer_returns_feature_disabled_when_flag_off() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let mut cfg = test_config();
    cfg.timers_enabled = false;
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    let (status, json) = post_say_text(app, "set a 10 minute timer").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(
        json["result"]["state"],
        Value::String("feature_disabled".into())
    );
    assert!(
        state.timer_service.snapshot().is_none(),
        "feature_disabled MUST NOT mutate timer state"
    );
}
