//! `/say` end-to-end tests for the timer skill (start, cancel, extend,
//! query) plus the `stop_everything` shortcut and the
//! `RADIOBOX_TIMERS_ENABLED=false` feature flag.
//!
//! These assert the AUDIBLE contract — that a timer command actually
//! dispatches `POST /play-canned/<id>` to the satellite (canned durations) or
//! falls back to Piper `/speak` (unusual durations / query) — not merely that
//! a `canned_ack` string appears in the JSON envelope. The old envelope-only
//! assertions locked a dead contract: nothing ever played the named WAV
//! (issue 01). The playback now flows through the confirmation seam.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const PIPER_VOICE: &str = "en_GB-northern_english_male-medium";

#[tokio::test]
async fn say_start_timer_dispatches_canned_wav() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "set a 10 minute timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(
        json["result"]["command"],
        Value::String("start_timer".into())
    );
    assert_eq!(json["result"]["duration_secs"], json!(600));
    assert!(json["result"]["timer_id"].is_string());
    // The dead playback-contract field is gone; playback is now audible.
    assert!(
        json["result"].get("canned_ack").is_none(),
        "canned_ack envelope field must be removed"
    );

    // The audible contract: the specific WAV was dispatched to the satellite.
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["timer-set-10-minutes".to_string()],
    );
    assert_eq!(
        *piper_count.lock().unwrap(),
        0,
        "a canned duration must not fall back to Piper"
    );
    // /play-canned already cancels the satellite's deferred ack, so the
    // canned-success path must NOT also issue /cancel-ack.
    assert_eq!(
        sat_calls.lock().unwrap().cancel_ack,
        0,
        "canned-success path must not issue /cancel-ack"
    );
    assert_eq!(
        json["result"]["tts"]["voice"],
        Value::String("canned".into())
    );
    assert!(!state.timer_service.snapshot().is_empty());
}

#[tokio::test]
async fn say_start_timer_unusual_duration_falls_back_to_piper() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 7, "heard_text": "set a 7 second timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    let app = router(state);
    let (status, json) = post_say_text(app, "set a 7 second timer").await;

    assert_eq!(status, StatusCode::OK);
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "an unusual duration has no canned WAV to dispatch"
    );
    assert_eq!(
        *piper_count.lock().unwrap(),
        1,
        "unusual duration must synthesise via Piper"
    );
    assert_eq!(
        json["result"]["tts"]["voice"],
        Value::String(PIPER_VOICE.into())
    );
    // The Piper path suppresses the satellite's deferred ack (which would
    // otherwise collide with the spoken prose) via a fire-and-forget
    // /cancel-ack — poll for it, since it races the /speak response.
    wait_for_cancel_ack(&sat_calls).await;
}

/// Poll the mock satellite until it has recorded a `/cancel-ack`. The Piper
/// fallback fires it fire-and-forget from a spawned task, so it can land a
/// few ms after the /say response returns.
async fn wait_for_cancel_ack(calls: &std::sync::Arc<std::sync::Mutex<SatelliteCannedCalls>>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if calls.lock().unwrap().cancel_ack >= 1 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Piper fallback never issued /cancel-ack"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn say_cancel_timer_dispatches_cancelled_wav() {
    let _guard = env_guard();
    let ollama =
        spawn_ollama_returning_tool("cancel_timer", json!({ "heard_text": "cancel the timer" }))
            .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    state
        .timer_service
        .set(std::time::Duration::from_secs(60), None);
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "cancel the timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("cancel_timer".into()));
    assert_eq!(json["result"]["had_timer"], Value::Bool(true));
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["timer-cancelled".to_string()],
    );
    assert!(state.timer_service.snapshot().is_empty());
}

#[tokio::test]
async fn say_cancel_timer_with_no_timer_dispatches_no_timer_wav() {
    let _guard = env_guard();
    let ollama =
        spawn_ollama_returning_tool("cancel_timer", json!({ "heard_text": "cancel the timer" }))
            .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    let app = router(state);
    let (status, json) = post_say_text(app, "cancel the timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["result"]["had_timer"], Value::Bool(false));
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["no-timer-running".to_string()],
    );
}

#[tokio::test]
async fn say_extend_timer_dispatches_added_wav() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "extend_timer",
        json!({ "delta_secs": 300, "heard_text": "add 5 minutes" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    state
        .timer_service
        .set(std::time::Duration::from_secs(600), None);
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "add 5 minutes").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("extend_timer".into()));
    assert_eq!(json["result"]["had_timer"], Value::Bool(true));
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["added-5-minutes".to_string()],
    );
    assert_eq!(
        state.timer_service.snapshot()[0].duration,
        std::time::Duration::from_secs(900)
    );
}

// spec: voice-timers/fifth-timer-at-the-cap-is-refused
#[tokio::test]
async fn say_start_timer_at_cap_refuses_via_piper_and_keeps_all_four() {
    // multi-timer-core group 1: at the cap (4), `start_timer` refuses
    // rather than evicting a running timer (2026-07-21 triage decision).
    // The refusal is a brand-new phrase with no canned WAV, so it must
    // go through Piper.
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    for _ in 0..4 {
        state
            .timer_service
            .set(std::time::Duration::from_secs(60), None);
    }
    let before = state.timer_service.snapshot();
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "set a 10 minute timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(json["result"]["state"], Value::String("at_cap".into()));
    assert_eq!(json["result"]["timer_count"], json!(4));
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "the at-cap refusal has no canned WAV"
    );
    assert_eq!(
        *piper_texts.lock().unwrap(),
        vec!["You already have four timers — cancel one first.".to_string()],
        "the at-cap refusal naming the cap must be spoken via Piper"
    );
    assert_eq!(
        state.timer_service.snapshot().len(),
        4,
        "refusing at the cap must not evict any running timer"
    );
    let after = state.timer_service.snapshot();
    for (b, a) in before.iter().zip(after.iter()) {
        assert_eq!(b.id, a.id, "running timers must be unaffected");
        assert_eq!(b.duration, a.duration);
        assert_eq!(b.started_at, a.started_at);
        assert_eq!(b.paused_at, a.paused_at);
    }
}

#[tokio::test]
async fn say_query_timer_falls_back_to_piper() {
    let _guard = env_guard();
    let ollama =
        spawn_ollama_returning_tool("query_timer", json!({ "heard_text": "how long left" })).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    state
        .timer_service
        .set(std::time::Duration::from_secs(245), None);
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "how long left").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("query_timer".into()));
    // "how long left" is never canned — the remaining time can't be baked.
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "query_timer must stay Piper-only"
    );
    assert_eq!(*piper_count.lock().unwrap(), 1);
    assert_eq!(
        json["result"]["tts"]["voice"],
        Value::String(PIPER_VOICE.into())
    );
}

#[tokio::test]
async fn say_stop_everything_dispatches_stopped_everything_wav() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "stop_everything",
        json!({ "heard_text": "stop everything" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    state
        .timer_service
        .set(std::time::Duration::from_secs(60), None);
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "stop everything").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("stop_everything".into()));
    assert_eq!(json["result"]["cancelled_timer"], Value::Bool(true));
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["stopped-everything".to_string()],
    );
    assert!(state.timer_service.snapshot().is_empty());
}

#[tokio::test]
async fn say_stop_everything_cancels_every_running_timer() {
    // stop_everything is the panic verb — with multi-timer-core, "stop
    // everything" must cancel ALL running timers, not just one.
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "stop_everything",
        json!({ "heard_text": "stop everything" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, _piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    state
        .timer_service
        .set(std::time::Duration::from_secs(60), Some("pasta".into()));
    state
        .timer_service
        .set(std::time::Duration::from_secs(300), Some("oven".into()));
    assert_eq!(state.timer_service.snapshot().len(), 2);
    let app = router(state.clone());
    let (status, json) = post_say_text(app, "stop everything").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("stop_everything".into()));
    assert_eq!(json["result"]["cancelled_timer"], Value::Bool(true));
    assert_eq!(json["result"]["cancelled_timer_count"], json!(2));
    // Spoken ack unchanged — still the single "Stopped everything." wav
    // regardless of how many timers were cancelled.
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["stopped-everything".to_string()],
    );
    assert!(
        state.timer_service.snapshot().is_empty(),
        "stop everything must cancel every timer, not just the most recent"
    );
}

/// voice-timers §8.2 — RADIOBOX_TIMERS_ENABLED=false short-circuits all
/// seven timer tools without touching TimerService / chime / resolver and
/// dispatches no audio.
#[tokio::test]
async fn say_start_timer_returns_feature_disabled_when_flag_off() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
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
        state.timer_service.snapshot().is_empty(),
        "feature_disabled MUST NOT mutate timer state"
    );
    // feature_disabled returns `confirmation: None` — no audio dispatch.
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "feature_disabled must dispatch no canned WAV"
    );
    assert_eq!(
        *piper_count.lock().unwrap(),
        0,
        "feature_disabled must not speak"
    );
}

/// `salvaged-state-change-announce-undo` — end-to-end proof of the REAL
/// plumbing (`ollama.rs::salvage_prose_tool_call` → `ToolCall.salvaged` →
/// `TimerSkill::dispatch`'s `let salvaged = chat_result...` →
/// `dispatch_timer` → `execute_start_timer`), not a hand-passed `salvaged`
/// literal. F4 replay shape (2026-07-24, turn `4daae538`): the skill
/// picker misroutes a garbled seek request to `timer`
/// (`TimerSkill::dispatch`'s scoped LLM call is only reachable — for text
/// its own regex doesn't match — via the picker choosing "timer" and the
/// router calling `dispatch` with an empty `Claim`), and the scoped
/// extraction itself falls back to prose-salvage. Enables the LLM picker
/// so the router actually reaches `TimerSkill::dispatch`'s scoped path
/// instead of the claim-phase regex (which would bypass the LLM/salvage
/// path entirely) or the aggregator fallthrough (covered separately by
/// `say_aggregator_salvaged_start_timer_announces_undo_and_arms`).
#[tokio::test]
async fn say_picker_routed_salvaged_start_timer_announces_undo_and_arms() {
    let _guard = env_guard();
    let ollama = spawn_ollama_picker_and_prose_stub(
        "timer",
        "start_timer(duration_secs=1500, heard_text='forward wine, 25 minutes.')".to_string(),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.skill_picker_enabled = true;
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    // "forward wine, 25 minutes." matches NO closed-vocab regex (it isn't
    // a "set/start ... timer" phrasing) — the router falls through the
    // claim phase to the picker, which this stub answers with "timer",
    // routing straight into `TimerSkill::dispatch`'s scoped LLM call.
    let (status, json) = post_say_text(app, "forward wine, 25 minutes.").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(json["result"]["duration_secs"], json!(1500));
    assert_eq!(
        json["result"]["salvaged"],
        Value::Bool(true),
        "the result envelope must record the low-trust provenance"
    );

    // The state change executed: a real timer armed.
    assert!(
        !state.timer_service.snapshot().is_empty(),
        "a salvaged start_timer must still arm — silence-by-refusal is not the fix"
    );

    // The confirmation actually spoken: announce+undo, via Piper (no
    // canned WAV exists for this wording — the trusted-path canned dispatch
    // must NOT have fired).
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "the salvaged-path wording has no canned WAV — must not hit /play-canned"
    );
    let spoken = piper_texts.lock().unwrap().clone();
    assert_eq!(spoken.len(), 1, "exactly one Piper /speak call");
    assert!(
        spoken[0].to_lowercase().contains("cancel"),
        "spoken confirmation must carry the undo hint, got {:?}",
        spoken[0]
    );
    assert_ne!(
        spoken[0], "Timer set for 25 minutes",
        "must not reuse the trusted-path ack verbatim"
    );
}

/// `salvaged-state-change-announce-undo` — the SAME salvage mechanism can
/// fire on the aggregator-fallthrough route (`llm_fallthrough.rs`'s
/// `resolve_via_llm` / `dispatch_resolved`), not just `TimerSkill`'s own
/// scoped dispatch. With no picker configured (`test_config`'s default),
/// an utterance matching no closed-vocab regex falls straight through to
/// `LlmFallthroughSkill::try_dispatch`, which makes exactly one
/// `/api/chat` call using the full aggregated tool set/prompt. Proves
/// `resolve_via_llm`'s `let salvaged = tool_call.salvaged;` actually
/// reaches `dispatch_resolved` → `dispatch_timer` on this route too.
#[tokio::test]
async fn say_aggregator_salvaged_start_timer_announces_undo_and_arms() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_prose(
        "start_timer(duration_secs=1500, heard_text='forward wine, 25 minutes.')".to_string(),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    // skill_picker_enabled stays false (test_config default) — this
    // exercises the picker-less aggregator-fallthrough route exclusively.
    let cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    let (status, json) = post_say_text(app, "forward wine, 25 minutes.").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(
        json["result"]["salvaged"],
        Value::Bool(true),
        "the aggregator route must also record the low-trust provenance"
    );
    assert!(
        !state.timer_service.snapshot().is_empty(),
        "a salvaged start_timer via the aggregator route must still arm"
    );
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "the salvaged-path wording has no canned WAV"
    );
    let spoken = piper_texts.lock().unwrap().clone();
    assert_eq!(spoken.len(), 1, "exactly one Piper /speak call");
    assert!(
        spoken[0].to_lowercase().contains("cancel"),
        "spoken confirmation must carry the undo hint, got {:?}",
        spoken[0]
    );
}

/// Satellite stub whose `/chime/start` hangs (keeps the chime active) and
/// whose `/chime/stop` is COUNTED — `is_active()` alone cannot observe a
/// missing silence under a hanging start, so the stop hit is the evidence.
async fn spawn_counting_chime_satellite(
) -> (TestServer, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use axum::routing::post;
    let stops = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = stops.clone();
    let router = axum::Router::new()
        .route(
            "/chime/start",
            post(|| async {
                std::future::pending::<()>().await;
                axum::Json(json!({}))
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let counted = counted.clone();
                async move {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    axum::Json(json!({ "stopped": true }))
                }
            }),
        );
    (spawn_server(router).await, stops)
}

async fn start_timer_with_chime(chime_active: bool) -> (Value, usize) {
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (satellite, stops) = spawn_counting_chime_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    if chime_active {
        state.chime.fire();
        let started = std::time::Instant::now();
        while !state.chime.is_active() {
            if started.elapsed() > std::time::Duration::from_millis(200) {
                panic!("chime never went active");
            }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    }

    let (status, json) = post_say_text(router(state.clone()), "set a 10 minute timer").await;
    assert_eq!(status, StatusCode::OK);
    (json, stops.load(std::sync::atomic::Ordering::SeqCst))
}

/// timer-improvements/06 item 3: starting a timer while the chime rings
/// silences the chime (like cancel), still arms the timer and keeps the
/// normal start ack.
#[tokio::test]
async fn say_start_timer_while_chime_rings_silences_chime() {
    let _guard = env_guard();
    let (json, stops) = start_timer_with_chime(true).await;
    assert_eq!(stops, 1, "satellite /chime/stop must be POSTed once");
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert!(json["result"]["timer_id"].is_string(), "new timer armed");
    assert_eq!(json["result"]["silenced_chime"], json!(true));
}

/// Chime idle: start behaves as before — no `/chime/stop` issued.
#[tokio::test]
async fn say_start_timer_without_chime_does_not_stop_chime() {
    let _guard = env_guard();
    let (json, stops) = start_timer_with_chime(false).await;
    assert_eq!(stops, 0);
    assert!(json["result"]["timer_id"].is_string());
    assert_eq!(json["result"]["silenced_chime"], json!(false));
}

// --- multi-timer fire pipeline (.scratch/timer-improvements/04) -----------

/// Satellite stub whose `/chime/start` rings until `/chime/stop` (like the
/// real satellite). Counts starts and stops: the evidence that a ring was
/// (or was not) silenced and that the queued ring started.
async fn spawn_stoppable_chime_satellite() -> (
    TestServer,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    use axum::routing::post;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let starts = Arc::new(AtomicUsize::new(0));
    let stops = Arc::new(AtomicUsize::new(0));
    let notify = Arc::new(tokio::sync::Notify::new());
    let (s, n1) = (starts.clone(), notify.clone());
    let (t, n2) = (stops.clone(), notify.clone());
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
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), stopped).await;
                    axum::Json(json!({ "completed": false, "interrupted": true, "played_ms": 1 }))
                }
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let (t, n) = (t.clone(), n2.clone());
                async move {
                    t.fetch_add(1, Ordering::SeqCst);
                    n.notify_waiters();
                    axum::Json(json!({ "stopped": true }))
                }
            }),
        );
    (spawn_server(router).await, starts, stops)
}

async fn wait_for_count(c: &std::sync::atomic::AtomicUsize, n: usize) {
    let started = std::time::Instant::now();
    while c.load(std::sync::atomic::Ordering::SeqCst) < n {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "count never reached {n}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// Test 4: timer A rings while timer B is pending; "cancel the timer"
/// cancels B (most recent pending) and must NOT silence A's ring.
#[tokio::test]
async fn say_cancel_pending_timer_does_not_silence_other_timers_ring() {
    let _guard = env_guard();
    let ollama =
        spawn_ollama_returning_tool("cancel_timer", json!({ "heard_text": "cancel the timer" }))
            .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (satellite, starts, stops) = spawn_stoppable_chime_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    state
        .timer_service
        .set(std::time::Duration::from_secs(600), None); // B, pending
    state.chime.fire(); // A, ringing
    wait_for_count(&starts, 1).await;

    let (status, json) = post_say_text(router(state.clone()), "cancel the timer").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["result"]["state"], json!("cancelled"));
    assert_eq!(json["result"]["silenced_chime"], json!(false));
    assert!(state.timer_service.snapshot().is_empty(), "B cancelled");
    assert_eq!(
        stops.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "A's ring must keep ringing"
    );
    assert!(state.chime.is_active());
    state.chime.silence().await; // tidy
}

/// Test 5: A rings with B queued; starting a new timer silences A only —
/// B then rings (decision 2: nothing drains the queue).
#[tokio::test]
async fn say_start_timer_while_ringing_silences_current_ring_and_queued_rings_next() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a new 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (satellite, starts, stops) = spawn_stoppable_chime_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    state.chime.fire(); // A
    state.chime.fire(); // B, queued behind A
    wait_for_count(&starts, 1).await;

    let (status, json) = post_say_text(router(state.clone()), "set a new 10 minute timer").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["result"]["silenced_chime"], json!(true));
    assert_eq!(stops.load(std::sync::atomic::Ordering::SeqCst), 1);
    wait_for_count(&starts, 2).await; // B rings next
    assert!(state.chime.is_active());
    state.chime.silence().await; // tidy
}

/// POST to a listening endpoint and return the status.
async fn post_listening(state: &std::sync::Arc<ServerState>, uri: &str) -> StatusCode {
    use tower::ServiceExt;
    router(state.clone())
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(axum::body::Body::from("{}"))
                .expect("listening request"),
        )
        .await
        .expect("listening response")
        .status()
}

/// A wake during a ring holds the fire queue (no announcement, no next
/// ring) until the listen resolves; `/listening/cancel` releases it. On
/// the pw-play backend the wake-duck ends the ring, so without the hold
/// the queued ring would start under the user's command.
#[tokio::test]
async fn wake_during_ring_holds_fire_queue_until_listen_resolves() {
    let _guard = env_guard();
    let (satellite, starts, _stops) = spawn_stoppable_chime_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    state.chime.fire();
    wait_for_count(&starts, 1).await;

    assert_eq!(
        post_listening(&state, "/listening/start").await,
        StatusCode::OK
    );
    assert!(
        state.chime.listen_held(),
        "wake over a ring must hold the queue"
    );

    assert_eq!(
        post_listening(&state, "/listening/cancel").await,
        StatusCode::OK
    );
    assert!(
        !state.chime.listen_held(),
        "a resolved listen releases the hold"
    );
    state.chime.silence().await; // tidy
}

/// Starting a timer while a COEXISTED timer rings silences that ring, and
/// the silenced ring must not announce: "Your N-minute timer is done."
/// would talk over the start acknowledgement ("no extra phrase").
#[tokio::test]
async fn say_start_timer_while_coexisted_ring_rings_does_not_announce() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a new 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (satellite, starts, stops) = spawn_stoppable_chime_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let announced = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let rec = announced.clone();
    state
        .chime
        .set_announcer(std::sync::Arc::new(move |text: String| {
            let rec = rec.clone();
            Box::pin(async move { rec.lock().unwrap().push(text) })
        }));

    state
        .chime
        .fire_timer(&radiobox_orchestrator::timer::Timer {
            id: uuid::Uuid::new_v4(),
            label: None,
            duration: std::time::Duration::from_secs(60),
            started_at: chrono::Utc::now(),
            paused_at: None,
            coexisted: true,
        });
    wait_for_count(&starts, 1).await;

    let (status, json) = post_say_text(router(state.clone()), "set a new 10 minute timer").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["result"]["silenced_chime"], json!(true));
    assert_eq!(stops.load(std::sync::atomic::Ordering::SeqCst), 1);
    let started = std::time::Instant::now();
    while state.chime.is_active() {
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(
        announced.lock().unwrap().is_empty(),
        "a silenced ring must not announce over the start ack: {:?}",
        announced.lock().unwrap()
    );
}

// --- start_timer vs an active chime: full observable contract -------------

/// Everything a start-timer-during-chime turn touches, counted: the
/// satellite's ring/stop and canned-ack dispatch, and the resolver's
/// duck/restore pair driven by the chime fire task.
struct ChimeStartRig {
    state: std::sync::Arc<ServerState>,
    chime_starts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    chime_stops: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    play_canned: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ducks: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    restores: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    piper_count: std::sync::Arc<std::sync::Mutex<usize>>,
    _servers: Vec<TestServer>,
}

async fn chime_start_rig() -> ChimeStartRig {
    use axum::routing::post;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let chime_starts = Arc::new(AtomicUsize::new(0));
    let chime_stops = Arc::new(AtomicUsize::new(0));
    let play_canned: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let notify = Arc::new(tokio::sync::Notify::new());
    let (s, n1) = (chime_starts.clone(), notify.clone());
    let (t, n2) = (chime_stops.clone(), notify.clone());
    let played = play_canned.clone();
    let satellite = axum::Router::new()
        .route(
            "/chime/start",
            post(move || {
                let (s, n) = (s.clone(), n1.clone());
                async move {
                    let stopped = n.notified();
                    tokio::pin!(stopped);
                    stopped.as_mut().enable();
                    s.fetch_add(1, Ordering::SeqCst);
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), stopped).await;
                    axum::Json(json!({ "completed": false, "interrupted": true, "played_ms": 1 }))
                }
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let (t, n) = (t.clone(), n2.clone());
                async move {
                    t.fetch_add(1, Ordering::SeqCst);
                    n.notify_waiters();
                    axum::Json(json!({ "stopped": true }))
                }
            }),
        )
        .route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let played = played.clone();
                    async move {
                        played.lock().unwrap().push(id.clone());
                        (
                            StatusCode::ACCEPTED,
                            axum::Json(json!({ "id": id, "dispatched": true })),
                        )
                    }
                },
            ),
        );
    let satellite = spawn_server(satellite).await;

    // Resolver stub: only the duck/restore hits are evidence; the chime
    // task ignores the response body (best-effort, logged on failure).
    let ducks = Arc::new(AtomicUsize::new(0));
    let restores = Arc::new(AtomicUsize::new(0));
    let (d, r) = (ducks.clone(), restores.clone());
    let resolver = axum::Router::new()
        .route(
            "/volume/duck",
            post(move || {
                let d = d.clone();
                async move {
                    d.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .route(
            "/volume/restore",
            post(move || {
                let r = r.clone();
                async move {
                    r.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            }),
        );
    let resolver = spawn_server(resolver).await;

    let (piper, piper_count) = spawn_piper_ok().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.resolver_url = resolver.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    ChimeStartRig {
        state,
        chime_starts,
        chime_stops,
        play_canned,
        ducks,
        restores,
        piper_count,
        _servers: vec![ollama, satellite, resolver, piper],
    }
}

/// Asserts the normal start acknowledgement and a running 10-minute timer.
fn assert_normal_ten_minute_start(rig: &ChimeStartRig, json: &Value) {
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(json["result"]["duration_secs"], json!(600));
    assert_eq!(json["result"]["salvaged"], json!(false));
    assert_eq!(
        *rig.play_canned.lock().unwrap(),
        vec!["timer-set-10-minutes".to_string()],
        "the normal start ack (canned 'Timer set for 10 minutes') must play"
    );
    assert_eq!(*rig.piper_count.lock().unwrap(), 0, "no Piper fallback");
    assert_eq!(json["result"]["tts"]["voice"], Value::String("canned".into()));
    let timers = rig.state.timer_service.snapshot();
    assert_eq!(timers.len(), 1, "exactly one new timer running");
    assert_eq!(timers[0].duration, std::time::Duration::from_secs(600));
    assert_eq!(
        json["result"]["timer_id"],
        Value::String(timers[0].id.to_string())
    );
}

/// Chime ringing (radio ducked) + "set a 10 minute timer": the chime is
/// silenced via `/chime/stop`, a 10-minute timer runs, the normal start
/// ack plays, and the chime task's restore step un-ducks the radio.
// spec: voice-timers/starting-a-timer-while-the-chime-rings-silences-it
#[tokio::test]
async fn say_start_timer_while_chime_rings_silences_arms_acks_and_restores() {
    let _guard = env_guard();
    let rig = chime_start_rig().await;
    rig.state.chime.fire();
    wait_for_count(&rig.chime_starts, 1).await;
    assert!(rig.state.chime.is_active(), "chime must be ringing");
    assert_eq!(rig.ducks.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(rig.restores.load(std::sync::atomic::Ordering::SeqCst), 0);

    let (status, json) = post_say_text(router(rig.state.clone()), "set a 10 minute timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(rig.chime_stops.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(json["result"]["silenced_chime"], json!(true));
    assert_normal_ten_minute_start(&rig, &json);
    wait_for_count(&rig.restores, 1).await;
    assert_eq!(rig.ducks.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// No chime active + "set a 10 minute timer": no `/chime/stop`, and the
/// timer starts with the normal acknowledgement.
// spec: voice-timers/starting-a-timer-with-no-chime-active-is-unchanged
#[tokio::test]
async fn say_start_timer_without_chime_sends_no_stop_and_acks_normally() {
    let _guard = env_guard();
    let rig = chime_start_rig().await;
    assert!(!rig.state.chime.is_active());

    let (status, json) = post_say_text(router(rig.state.clone()), "set a 10 minute timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(rig.chime_stops.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(json["result"]["silenced_chime"], json!(false));
    assert_normal_ten_minute_start(&rig, &json);
}
