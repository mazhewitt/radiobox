//! Integration coverage for the reclaim voice command's dispatch wiring
//! (reclaim-kitchen-spotify-speaker, spec scenario "Voice command surfaces
//! failure").
//!
//! The in-module unit tests in `skills/reclaim_speaker.rs` cover the claim
//! regex and the pure `reclaim_response` mapping, but nothing exercises
//! `ReclaimSpeakerSkill::dispatch` end-to-end through a real
//! `OrchestratorContext`. This test closes that gap: it builds a `ServerState`
//! with reclaim DISABLED (so `reclaim_kitchen_device` returns `None` without a
//! host trigger), dispatches the skill, and asserts it routes to the
//! offline-failure branch. It would fail if `dispatch_reclaim` were ever gutted
//! to unconditionally return a success `SkillOutcome`.

use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, ReclaimSpeakerSkill};
use radiobox_voice::skill::{Claim, Skill, Utterance};

fn test_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::env::temp_dir()
            .join(format!("radiobox-test-timer-{}.json", uuid::Uuid::new_v4())),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-test-act-{}", uuid::Uuid::new_v4())),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir()
            .join(format!("radiobox-test-prefs-{}.json", uuid::Uuid::new_v4())),
        skill_picker_enabled: false,
        skill_picker_kind: radiobox_orchestrator::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/spotify-token-nonexistent-for-reclaim-voice.json",
        ),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        // Reclaim disabled: reclaim_for short-circuits to None with no sentinel
        // write, so dispatch must take the offline-failure branch.
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-reclaim-voice.request",
        ),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
    }
}

#[tokio::test]
async fn reclaim_voice_command_dispatch_speaks_offline_when_reclaim_unavailable() {
    let state = ServerState::new(test_config()).expect("server state");
    let ctx = OrchestratorContext::new(state);

    let skill = ReclaimSpeakerSkill::new();
    let utt = Utterance::text("take back the kitchen speaker");

    // Sanity: the skill claims the utterance.
    assert!(
        skill.claim(&ctx, &utt).await.is_some(),
        "reclaim-speaker must claim 'take back the kitchen speaker'"
    );

    // Dispatch must route through reclaim_kitchen_device → None → offline
    // failure (NOT a success confirmation). A gutted dispatch that always
    // returned Ok would fail this assertion.
    let outcome = skill.dispatch(&ctx, &utt, Claim::empty()).await;
    let failure = outcome.expect_err("reclaim must fail when the device cannot be reclaimed");
    assert_eq!(
        failure.message, "reclaim_speaker_offline",
        "dispatch must take the offline branch when reclaim yields no device"
    );
    assert!(
        !failure.speak_error_on_failure,
        "the offline branch speaks its own error then returns a silent failure"
    );
}
