//! voice-timers: the regex-claimed timer control commands (cancel, pause,
//! resume, extend, query) and the "stop everything" panic verb, driven
//! end-to-end through `/say`. Each test proves no LLM call was made (a
//! counting Ollama stub stays at zero), the `TimerService` state change,
//! and the confirmation the satellite / Piper received.

mod http_common;

use axum::http::StatusCode;
use axum::routing::post;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::path::Path;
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

/// Ollama stub that counts every request and answers 500, so any LLM call
/// is both visible (count > 0) and unable to produce a timer tool.
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let router = axum::Router::new().fallback(move || {
        let counted = counted.clone();
        async move {
            counted.fetch_add(1, Ordering::SeqCst);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    });
    (spawn_server(router).await, calls)
}

fn persisted_timers(path: &Path) -> Vec<Value> {
    // The service deletes the file when the collection is empty.
    let Ok(on_disk) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let v: Value = serde_json::from_str(&on_disk).expect("timer state is JSON");
    v["timers"].as_array().cloned().expect("versioned envelope")
}

struct Rig {
    state: Arc<ServerState>,
    sat_calls: Arc<Mutex<SatelliteCannedCalls>>,
    ollama_calls: Arc<AtomicUsize>,
    state_path: std::path::PathBuf,
    _tmp: tempfile::TempDir,
    _servers: Vec<TestServer>,
}

async fn rig(piper: TestServer) -> Rig {
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (sat, sat_calls) = spawn_canned_satellite().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let state_path = tmp.path().join("timers.json");
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.timer_state_path = state_path.clone();
    let state = ServerState::new(cfg).expect("server state");
    Rig { state, sat_calls, ollama_calls, state_path, _tmp: tmp, _servers: vec![ollama, sat, piper] }
}

async fn assert_canned_only(rig: &Rig, piper_count: &Arc<Mutex<usize>>, id: &str) {
    wait_until("canned dispatch", || !rig.sat_calls.lock().unwrap().play_canned.is_empty())
        .await;
    assert_eq!(rig.sat_calls.lock().unwrap().play_canned, vec![id.to_string()]);
    assert_eq!(*piper_count.lock().unwrap(), 0, "canned WAV, not Piper");
    assert_eq!(rig.ollama_calls.load(Ordering::SeqCst), 0, "no LLM call");
}

// spec: voice-timers/cancel-an-active-timer
#[tokio::test]
async fn cancel_the_timer_removes_it_persists_empty_and_plays_timer_cancelled() {
    let _guard = env_guard();
    let (piper, piper_count) = spawn_piper_ok().await;
    let rig = rig(piper).await;
    rig.state.timer_service.set(Duration::from_secs(600), None);
    assert_eq!(persisted_timers(&rig.state_path).len(), 1);

    let (status, body) = post_say_text(router(rig.state.clone()), "cancel the timer").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("cancel_timer"), "{body}");
    assert_eq!(body["result"]["state"], json!("cancelled"), "{body}");
    assert_eq!(body["result"]["had_timer"], json!(true), "{body}");
    assert!(rig.state.timer_service.snapshot().is_empty(), "removed from state");
    assert!(persisted_timers(&rig.state_path).is_empty(), "empty state persisted to disk");
    assert_canned_only(&rig, &piper_count, "timer-cancelled").await;
}

// spec: voice-timers/pause-an-active-timer
#[tokio::test]
async fn pause_the_timer_freezes_countdown_and_plays_timer_paused() {
    let _guard = env_guard();
    let (piper, piper_count) = spawn_piper_ok().await;
    let rig = rig(piper).await;
    rig.state.timer_service.set(Duration::from_secs(240), None);

    let before = chrono::Utc::now();
    let (status, body) = post_say_text(router(rig.state.clone()), "pause the timer").await;
    let after = chrono::Utc::now();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("pause_timer"), "{body}");
    assert_eq!(body["result"]["state"], json!("paused"), "{body}");
    let t = rig.state.timer_service.snapshot().pop().expect("timer still held");
    let paused_at = t.paused_at.expect("paused_at recorded");
    assert!(paused_at >= before && paused_at <= after, "paused_at = now");
    // No longer counts down: an hour later it still has the same time left
    // and does not fire.
    let at_pause = t.remaining(paused_at).expect("time left at pause");
    assert!(at_pause > Duration::from_secs(230), "{at_pause:?}");
    let later = paused_at + chrono::Duration::hours(1);
    assert_eq!(t.remaining(later), Some(at_pause));
    assert!(rig.state.timer_service.tick_at(later).is_empty(), "paused timer never fires");
    assert_canned_only(&rig, &piper_count, "timer-paused").await;
}

// spec: voice-timers/resume-a-paused-timer
#[tokio::test]
async fn resume_the_timer_restores_remaining_and_plays_timer_resumed() {
    let _guard = env_guard();
    let (piper, piper_count) = spawn_piper_ok().await;
    let rig = rig(piper).await;
    let now = chrono::Utc::now();
    // 300 s timer that ran 60 s, then paused 60 s ago: 240 s remain.
    let started = now - chrono::Duration::seconds(120);
    rig.state.timer_service.set_at(Duration::from_secs(300), None, started);
    rig.state
        .timer_service
        .pause_at(radiobox_orchestrator::timer::service::Selector::MostRecent, now - chrono::Duration::seconds(60));
    let paused = rig.state.timer_service.snapshot().pop().unwrap();
    assert_eq!(paused.remaining(chrono::Utc::now()), Some(Duration::from_secs(240)));

    let before = chrono::Utc::now();
    let (status, body) = post_say_text(router(rig.state.clone()), "resume the timer").await;
    let after = chrono::Utc::now();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("resume_timer"), "{body}");
    assert_eq!(body["result"]["state"], json!("running"), "{body}");
    let t = rig.state.timer_service.snapshot().pop().unwrap();
    assert!(t.paused_at.is_none(), "paused_at cleared");
    assert!(t.started_at > started, "started_at moved forward by the pause span");
    // At the resume instant (somewhere in [before, after]) 240 s remain.
    let tol = Duration::from_millis(2);
    let at_before = t.remaining(before).unwrap();
    let at_after = t.remaining(after).unwrap();
    assert!(at_before + tol >= Duration::from_secs(240), "{at_before:?}");
    assert!(at_after <= Duration::from_secs(240) + tol, "{at_after:?}");
    assert_canned_only(&rig, &piper_count, "timer-resumed").await;
}

// spec: voice-timers/extend-an-active-timer
#[tokio::test]
async fn add_5_minutes_to_the_timer_extends_by_300s_and_plays_added_5_minutes() {
    let _guard = env_guard();
    let (piper, piper_count) = spawn_piper_ok().await;
    let rig = rig(piper).await;
    // 120 s timer started 60 s ago: 60 s remain.
    let started = chrono::Utc::now() - chrono::Duration::seconds(60);
    rig.state.timer_service.set_at(Duration::from_secs(120), None, started);

    let (status, body) =
        post_say_text(router(rig.state.clone()), "add 5 minutes to the timer").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("extend_timer"), "{body}");
    assert_eq!(body["result"]["delta_secs"], json!(300), "{body}");
    let t = rig.state.timer_service.snapshot().pop().unwrap();
    assert_eq!(t.started_at, started);
    // At the instant 60 s remained, 360 s now remain.
    assert_eq!(
        t.remaining(started + chrono::Duration::seconds(60)),
        Some(Duration::from_secs(360))
    );
    assert_canned_only(&rig, &piper_count, "added-5-minutes").await;
}

// spec: voice-timers/query-remaining-time
#[tokio::test]
async fn how_long_left_speaks_remaining_via_piper_with_remaining_secs() {
    let _guard = env_guard();
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let rig = rig(piper).await;
    // A 245 s timer whose start lies 60 s ahead of the orchestrator's clock:
    // elapsed clamps to zero, so exactly 245 s remain whenever the query runs
    // (no sub-second drift under load).
    let start = chrono::Utc::now() + chrono::Duration::seconds(60);
    rig.state.timer_service.set_at(Duration::from_secs(245), None, start);

    let (status, body) = post_say_text(router(rig.state.clone()), "how long left").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("query_timer"), "{body}");
    assert_eq!(body["result"]["remaining_secs"], json!(245), "{body}");
    wait_until("piper speak", || !piper_texts.lock().unwrap().is_empty()).await;
    assert_eq!(
        piper_texts.lock().unwrap().clone(),
        vec!["4 minutes and 5 seconds remaining.".to_string()]
    );
    assert!(rig.sat_calls.lock().unwrap().play_canned.is_empty(), "no canned WAV");
    assert_eq!(rig.ollama_calls.load(Ordering::SeqCst), 0, "no LLM call");
}

/// Satellite stub: `/chime/start` rings until `/chime/stop`; `/chime/stop`
/// logs how many timers were on disk at that moment; `/play-canned/<id>`
/// logs the id.
async fn spawn_panic_satellite(
    events: Arc<Mutex<Vec<String>>>,
    state_path: std::path::PathBuf,
) -> (TestServer, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let notify = Arc::new(tokio::sync::Notify::new());
    let (s, n1) = (starts.clone(), notify.clone());
    let (e2, e3) = (events.clone(), events.clone());
    let router = axum::Router::new()
        .route(
            "/chime/start",
            post(move || {
                let (s, n) = (s.clone(), n1.clone());
                async move {
                    let stopped = n.notified();
                    tokio::pin!(stopped);
                    stopped.as_mut().enable();
                    s.fetch_add(1, Ordering::SeqCst);
                    let _ = tokio::time::timeout(Duration::from_secs(10), stopped).await;
                    axum::Json(json!({ "completed": false, "interrupted": true, "played_ms": 1 }))
                }
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let (e, n, p) = (e2.clone(), notify.clone(), state_path.clone());
                async move {
                    let left = persisted_timers(&p).len();
                    e.lock().unwrap().push(format!("chime_stop timers_left={left}"));
                    n.notify_waiters();
                    axum::Json(json!({ "stopped": true }))
                }
            }),
        )
        .route(
            "/play-canned/:id",
            post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let e = e3.clone();
                async move {
                    e.lock().unwrap().push(format!("play_canned {id}"));
                    (StatusCode::ACCEPTED, axum::Json(json!({ "id": id, "dispatched": true })))
                }
            }),
        );
    (spawn_server(router).await, starts)
}

// spec: voice-timers/panic-verb-during-chime-and-radio
#[tokio::test]
async fn stop_everything_cancels_all_timers_then_chime_then_playback() {
    let _guard = env_guard();
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let events = Arc::new(Mutex::new(Vec::new()));
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let state_path = tmp.path().join("timers.json");
    let (satellite, starts) = spawn_panic_satellite(events.clone(), state_path.clone()).await;
    let resolver_events = events.clone();
    let resolver = spawn_server(axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let e = resolver_events.clone();
        async move {
            e.lock().unwrap().push(format!("resolver {}", uri.path()));
            axum::Json(json!({}))
        }
    }))
    .await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.resolver_url = resolver.base_url.clone();
    cfg.timer_state_path = state_path.clone();
    let state = ServerState::new(cfg).expect("server state");

    // Two timers set, and a chime ringing over the (ducked) radio.
    state.timer_service.set(Duration::from_secs(600), None);
    state.timer_service.set(Duration::from_secs(900), None);
    state.chime.fire();
    wait_until("chime ringing", || starts.load(Ordering::SeqCst) == 1).await;
    wait_until("radio ducked", || {
        events.lock().unwrap().iter().any(|e| e == "resolver /volume/duck")
    })
    .await;

    let (status, body) = post_say_text(router(state.clone()), "stop everything").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("stop_everything"), "{body}");
    assert_eq!(body["result"]["cancelled_timer"], json!(true), "{body}");
    assert_eq!(body["result"]["cancelled_timer_count"], json!(2), "{body}");
    assert!(state.timer_service.snapshot().is_empty(), "all timers cancelled");
    assert_eq!(ollama_calls.load(Ordering::SeqCst), 0, "no LLM call");
    wait_until("canned ack", || {
        events.lock().unwrap().iter().any(|e| e.starts_with("play_canned"))
    })
    .await;
    let log = events.lock().unwrap().clone();
    let pos = |needle: &str| {
        log.iter().position(|e| e == needle).unwrap_or_else(|| panic!("{needle} missing: {log:?}"))
    };
    // Timers were already cancelled (on disk) when the chime was silenced,
    // and playback was stopped after the chime.
    let chime = pos("chime_stop timers_left=0");
    let stop = pos("resolver /stop");
    assert!(chime < stop, "chime silenced before playback stop: {log:?}");
    assert_eq!(
        log.iter().filter(|e| e.starts_with("play_canned")).cloned().collect::<Vec<_>>(),
        vec!["play_canned stopped-everything".to_string()]
    );
    assert_eq!(*piper_count.lock().unwrap(), 0, "canned WAV, not Piper");
    drop((ollama, resolver, satellite, tmp));
}

// spec: voice-timers/set-a-10-minute-timer-from-voice
#[tokio::test]
async fn set_a_10_minute_timer_regex_claims_records_one_timer_and_plays_timer_set_10_minutes() {
    let _guard = env_guard();
    let (piper, piper_count) = spawn_piper_ok().await;
    let rig = rig(piper).await;
    assert!(rig.state.timer_service.snapshot().is_empty(), "no timer running");

    let before = chrono::Utc::now();
    let (status, body) =
        post_say_text(router(rig.state.clone()), "set a 10 minute timer").await;
    let after = chrono::Utc::now();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("start_timer"), "{body}");
    assert_eq!(body["result"]["duration_secs"], json!(600), "{body}");
    let timers = rig.state.timer_service.snapshot();
    assert_eq!(timers.len(), 1, "a single timer");
    assert_eq!(timers[0].duration, Duration::from_secs(600));
    assert!(timers[0].started_at >= before && timers[0].started_at <= after, "started_at = now");
    assert_canned_only(&rig, &piper_count, "timer-set-10-minutes").await;
}

// spec: voice-timers/set-a-10-minute-timer-from-voice
#[tokio::test]
async fn set_a_10_minute_timer_falls_back_to_piper_when_the_wav_is_missing() {
    let _guard = env_guard();
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let canned = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = canned.clone();
    let satellite = spawn_server(axum::Router::new().route(
        "/play-canned/:id",
        post(move |axum::extract::Path(id): axum::extract::Path<String>| {
            let t = tracked.clone();
            async move {
                t.lock().unwrap().push(id);
                StatusCode::NOT_FOUND
            }
        }),
    ))
    .await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.timer_state_path = tmp.path().join("timers.json");
    let state = ServerState::new(cfg).expect("server state");

    let (status, body) = post_say_text(router(state.clone()), "set a 10 minute timer").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(state.timer_service.snapshot().len(), 1);
    wait_until("piper fallback", || !piper_texts.lock().unwrap().is_empty()).await;
    assert_eq!(canned.lock().unwrap().clone(), vec!["timer-set-10-minutes".to_string()]);
    assert_eq!(piper_texts.lock().unwrap().clone(), vec!["Timer set for 10 minutes".to_string()]);
    assert_eq!(ollama_calls.load(Ordering::SeqCst), 0, "no LLM call");
    drop((ollama, satellite, piper, tmp));
}

// spec: voice-timers/second-timer-adds-instead-of-replacing
#[tokio::test]
async fn second_5_minute_timer_runs_alongside_the_first_and_plays_timer_set_5_minutes() {
    let _guard = env_guard();
    let (piper, piper_count) = spawn_piper_ok().await;
    let rig = rig(piper).await;
    // First timer: 600 s started 420 s ago, so 3 minutes left.
    let first_started = chrono::Utc::now() - chrono::Duration::seconds(420);
    rig.state.timer_service.set_at(Duration::from_secs(600), None, first_started);
    let first = rig.state.timer_service.snapshot().pop().unwrap();

    let before = chrono::Utc::now();
    let (status, body) = post_say_text(router(rig.state.clone()), "set a 5 minute timer").await;
    let after = chrono::Utc::now();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("start_timer"), "{body}");
    let timers = rig.state.timer_service.snapshot();
    assert_eq!(timers.len(), 2, "added, not replaced: {timers:?}");
    let kept = timers.iter().find(|t| t.id == first.id).expect("first timer still held");
    assert_eq!(kept.duration, first.duration, "first timer unaffected");
    assert_eq!(kept.started_at, first.started_at, "first timer unaffected");
    assert_eq!(kept.paused_at, None);
    let second = timers.iter().find(|t| t.id != first.id).expect("second timer");
    assert_eq!(second.duration, Duration::from_secs(300));
    assert!(second.started_at >= before && second.started_at <= after);
    // Both count down together: 1 s on, each has lost a second.
    let later = after + chrono::Duration::seconds(1);
    assert!(second.remaining(later).unwrap() < Duration::from_secs(300));
    assert!(kept.remaining(later).unwrap() < kept.remaining(before).unwrap());
    assert_canned_only(&rig, &piper_count, "timer-set-5-minutes").await;
}
