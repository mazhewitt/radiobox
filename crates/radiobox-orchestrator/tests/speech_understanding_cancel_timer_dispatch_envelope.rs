//! `speech-understanding` cancel-timer dispatch: "cancel the timer" through
//! the real `/say` handler cancels the most recently set timer (or reports
//! that none is running), shapes the envelope, and plays the canned ack
//! through the confirmation seam (`POST /play-canned/<id>`) with no
//! `canned_ack` envelope field.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::time::Duration;

// spec: speech-understanding/cancel-timer-dispatch-path
#[tokio::test]
async fn cancel_timer_cancels_most_recent_and_plays_timer_cancelled_ack() {
    let _guard = env_guard();
    let ollama =
        spawn_ollama_returning_tool("cancel_timer", json!({ "heard_text": "cancel the timer" }))
            .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    state.timer_service.set(Duration::from_secs(600), None);
    let older = state.timer_service.snapshot()[0].id;
    state.timer_service.set(Duration::from_secs(60), None);
    let newest = state
        .timer_service
        .snapshot()
        .into_iter()
        .find(|t| t.id != older)
        .expect("second timer")
        .id;

    let (status, json) = post_say_text(router(state.clone()), "cancel the timer").await;

    assert_eq!(status, StatusCode::OK);
    // TimerService::cancel addressed the most recently set timer.
    let remaining: Vec<_> = state
        .timer_service
        .snapshot()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(remaining, vec![older], "only the newest ({newest}) is cancelled");

    assert_eq!(json["tool"], Value::String("cancel_timer".into()), "{json}");
    assert_eq!(json["result"]["command"], json!("cancel_timer"), "{json}");
    assert_eq!(json["result"]["had_timer"], Value::Bool(true), "{json}");
    assert_eq!(json["result"]["state"], json!("cancelled"), "{json}");
    assert!(json["result"].get("canned_ack").is_none(), "{json}");
    assert!(json.get("canned_ack").is_none(), "{json}");
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["timer-cancelled".to_string()],
    );
}

// spec: speech-understanding/cancel-timer-with-no-running-timer
#[tokio::test]
async fn cancel_timer_with_nothing_running_plays_no_timer_running_ack() {
    let _guard = env_guard();
    let ollama =
        spawn_ollama_returning_tool("cancel_timer", json!({ "heard_text": "cancel the timer" }))
            .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    assert!(state.timer_service.snapshot().is_empty());
    assert!(!state.chime.is_active(), "no chime may be ringing");

    let (status, json) = post_say_text(router(state.clone()), "cancel the timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("cancel_timer".into()), "{json}");
    assert_eq!(json["result"]["had_timer"], Value::Bool(false), "{json}");
    assert_eq!(json["result"]["state"], json!("no_timer"), "{json}");
    assert!(json["result"].get("canned_ack").is_none(), "{json}");
    assert!(json.get("canned_ack").is_none(), "{json}");
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["no-timer-running".to_string()],
    );
}
