//! speech-understanding: the regex pre-parser keeps timer-shaped
//! utterances away from playback control.

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, PlaybackControlSkill, TimerSkill};
use radiobox_voice::skill::{Skill, Utterance};
use radiobox_voice::ResolvedPlayable;

fn ctx() -> OrchestratorContext {
    OrchestratorContext::new(ServerState::new(Config::test_default()).expect("state"))
}

/// "stop the timer" resolves to `CancelTimer` and is NOT claimed as
/// `playback_control(stop)`.
// spec: speech-understanding/stop-the-timer-matches-cancel-timer-not-playback-control
#[tokio::test]
async fn stop_the_timer_claims_cancel_timer_not_playback_stop() {
    let ctx = ctx();
    let utt = Utterance::text("stop the timer");

    let claim = TimerSkill::new()
        .claim(&ctx, &utt)
        .await
        .expect("TimerSkill must claim 'stop the timer'");
    let resolved = claim
        .stored_resolved
        .expect("regex claim stashes its resolved command");
    assert!(
        matches!(resolved.playable, ResolvedPlayable::CancelTimer),
        "expected CancelTimer, got {:?}",
        resolved.playable
    );

    assert!(
        PlaybackControlSkill::new().claim(&ctx, &utt).await.is_none(),
        "playback_control must NOT claim 'stop the timer' (would be Playback(Stop))"
    );
}
