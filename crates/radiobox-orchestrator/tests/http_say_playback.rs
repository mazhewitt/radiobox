//! `/say` end-to-end tests for the playback-control skill, including the
//! chime-context override (voice-timers §4.6 / Decision 4) and the bare
//! "stop" regression check (§7.4) that keeps the override quiet when the
//! chime is idle.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

/// Chime context override (voice-timers §4.6, Decision 4): while a chime
/// is firing, Gemma's `playback_control(stop)` is intercepted by the
/// orchestrator and dispatched as silence_chime — NOT routed to the
/// resolver stop. Bare "stop" silences the alarm; the radio keeps
/// playing.
#[tokio::test]
async fn say_playback_stop_during_chime_overrides_to_silence() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "playback_control",
        json!({ "action": "stop", "heard_text": "stop" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let satellite = spawn_hanging_satellite_stub().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    state.chime.fire();
    let started = std::time::Instant::now();
    while !state.chime.is_active() {
        if started.elapsed() > std::time::Duration::from_millis(200) {
            panic!("chime never went active");
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }

    let app = router(state.clone());
    let (status, json) = post_say_text(app, "stop").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("silence_chime".into()));
    assert_eq!(
        json["result"]["command"],
        Value::String("silence_chime".into())
    );
}

/// voice-timers §7.4 — bare "stop" with NO chime active falls through to
/// the LLM's playback_control(stop) path unchanged. Regression check:
/// the chime-context override (§4.6) MUST NOT fire when the chime is
/// idle.
// spec: speech-understanding/stop-with-no-chime-stops-the-radio
#[tokio::test]
async fn say_bare_stop_without_chime_falls_through_to_playback_control() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "playback_control",
        json!({ "action": "stop", "heard_text": "stop" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    // Chime MUST be idle for this regression check.
    assert!(!state.chime.is_active());
    let app = router(state.clone());

    let (status, json) = post_say_text(app, "stop").await;
    assert_eq!(status, StatusCode::OK);
    // Tool stays as the LLM's playback_control choice — NOT silenced
    // into silence_chime.
    assert_eq!(json["tool"], Value::String("playback_control".into()));
    assert_ne!(json["tool"], Value::String("silence_chime".into()));
}

/// `/say "pause"` produces a `playback_control` command with action
/// `pause`. The Ollama stub only answers with prose, so the command can
/// only come from the playback-control skill's own claim, not the LLM.
// spec: speech-understanding/playback-control-utterance
#[tokio::test]
async fn say_pause_produces_playback_control_pause() {
    let _guard = env_guard();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state);

    let (status, json) = post_say_text(app, "pause").await;
    assert_eq!(status, StatusCode::OK, "body: {json}");
    assert_eq!(json["tool"], Value::String("playback_control".into()), "body: {json}");
    assert_eq!(json["result"]["action"], Value::String("pause".into()), "body: {json}");
}

/// `/say "play Radio 4"` carries `heard_text` equal to the verbatim text
/// input, unmodified by normalisation.
// spec: speech-understanding/heard-text-accompanies-a-text-mode-command
#[tokio::test]
async fn say_play_radio_4_heard_text_is_the_verbatim_input() {
    let _guard = env_guard();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state);

    let (status, json) = post_say_text(app, "play Radio 4").await;
    assert_eq!(status, StatusCode::OK, "body: {json}");
    assert_eq!(json["tool"], Value::String("play_live_radio".into()), "body: {json}");
    assert_eq!(json["result"]["heard_text"], Value::String("play Radio 4".into()), "body: {json}");
}
