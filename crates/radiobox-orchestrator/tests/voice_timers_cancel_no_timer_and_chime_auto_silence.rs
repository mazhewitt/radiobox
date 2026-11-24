//! voice-timers: "cancel the timer" with nothing running plays the canned
//! "No timer running" WAV, and a chime the satellite auto-silences (60 s cap)
//! still un-ducks the radio, with the fired timer already gone from state.
//!
//! The satellite half of the auto-silence (the 60 s cap itself) is proven in
//! `satellite/tests/test_voice_timers_chime_auto_silence_cap.py`.

mod http_common;

use axum::http::StatusCode;
use axum::routing::post;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::timer::service::Selector;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

async fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let started = Instant::now();
    while !cond() {
        assert!(started.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// spec: voice-timers/cancel-with-no-timer-running
#[tokio::test]
async fn cancel_the_timer_with_none_running_plays_no_timer_running() {
    let _guard = env_guard();
    // No LLM is needed (the timer regex claims the phrase); keep it off any
    // real Ollama.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.timer_state_path = tmp.path().join("timers.json");
    let state = ServerState::new(cfg).expect("server state");
    assert!(state.timer_service.snapshot().is_empty(), "no timer is running");

    let (status, body) = post_say_text(router(state.clone()), "cancel the timer").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("cancel_timer"), "{body}");
    // TimerService::cancel found nothing to cancel.
    assert_eq!(body["result"]["state"], json!("no_timer"), "{body}");
    assert!(
        state.timer_service.cancel(Selector::MostRecent).expect_most_recent().is_none(),
        "TimerService::cancel returns None with no timer running"
    );
    // The confirmation seam dispatched the canned WAV to the satellite.
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["no-timer-running".to_string()],
    );
    assert_eq!(*piper_count.lock().unwrap(), 0, "canned WAV, not Piper");
    assert_eq!(body["result"]["had_timer"], Value::Bool(false), "{body}");
}

/// Satellite whose `/chime/start` reports the 60 s auto-silence verdict.
async fn spawn_auto_silencing_satellite() -> (TestServer, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let s = starts.clone();
    let router = axum::Router::new().route(
        "/chime/start",
        post(move || {
            let s = s.clone();
            async move {
                s.fetch_add(1, Ordering::SeqCst);
                axum::Json(json!({
                    "completed": false,
                    "interrupted": false,
                    "auto_silenced": true,
                    "played_ms": 60_000
                }))
            }
        }),
    );
    (spawn_server(router).await, starts)
}

async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let recorded = recorded.clone();
        async move {
            recorded.lock().unwrap().push(uri.path().to_string());
            axum::Json(json!({}))
        }
    });
    (spawn_server(router).await, calls)
}

// spec: voice-timers/chime-auto-silences-after-60-seconds
#[tokio::test]
async fn auto_silenced_chime_restores_radio_and_fired_timer_is_gone() {
    let _guard = env_guard();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (resolver, resolver_calls) = spawn_recording_resolver().await;
    let (satellite, starts) = spawn_auto_silencing_satellite().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.satellite_url = satellite.base_url.clone();
    cfg.timer_state_path = tmp.path().join("timers.json");
    let state = ServerState::new(cfg).expect("server state");

    // A timer runs, then expires and fires.
    state.timer_service.set(Duration::from_secs(60), None);
    let fired = state
        .timer_service
        .tick_at(chrono::Utc::now() + chrono::Duration::seconds(61));
    assert_eq!(fired.len(), 1, "the expired timer fires");
    state.chime.fire_timer(&fired[0].timer);

    wait_until("chime started", || starts.load(Ordering::SeqCst) == 1).await;
    // The satellite auto-silenced the chime; the radio is restored.
    wait_until("restore", || {
        resolver_calls.lock().unwrap().iter().any(|p| p == "/volume/restore")
    })
    .await;
    wait_until("chime idle", || !state.chime.is_active()).await;
    assert_eq!(
        resolver_calls.lock().unwrap().clone(),
        vec!["/volume/duck".to_string(), "/volume/restore".to_string()],
        "the duck under the chime is undone after the auto-silence"
    );

    // The fired timer left the timer list (no fired-and-unacked state), in
    // memory and on disk.
    assert!(state.timer_service.snapshot().is_empty());
    let on_disk = std::fs::read_to_string(tmp.path().join("timers.json")).unwrap_or_default();
    let persisted: Value = serde_json::from_str(&on_disk).unwrap_or(json!({ "timers": [] }));
    assert_eq!(
        persisted["timers"].as_array().map(|a| a.len()).unwrap_or(0),
        0,
        "persisted state holds no fired timer: {on_disk}"
    );
}
