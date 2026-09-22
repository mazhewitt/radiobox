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

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, ReclaimSpeakerSkill};
use radiobox_voice::skill::{Claim, Skill, Utterance};

fn test_config() -> Config {
    Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        // Reclaim disabled: reclaim_for short-circuits to None with no sentinel
        // write, so dispatch must take the offline-failure branch.
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim-voice.request"),
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/spotify-token-nonexistent-for-reclaim-voice.json",
        ),
        ..Config::test_default()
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
