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
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    for _ in 0..4 {
        state
            .timer_service
            .set(std::time::Duration::from_secs(60), None);
    }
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
        *piper_count.lock().unwrap(),
        1,
        "the at-cap refusal must be spoken via Piper"
    );
    assert_eq!(
        state.timer_service.snapshot().len(),
        4,
        "refusing at the cap must not evict any running timer"
    );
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
async fn spawn_counting_chime_satellite() -> (TestServer, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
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
