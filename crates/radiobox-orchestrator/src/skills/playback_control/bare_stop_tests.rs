//! Bare "stop" vs the timer / stop-everything regexes
//! (speech-understanding: regex pre-parser order-sensitivity).

use radiobox_voice::skill::{Skill, Utterance};
use radiobox_voice::ResolvedPlayable;

use super::PlaybackControlSkill;
use crate::config::Config;
use crate::server::ServerState;
use crate::skills::stop_everything::StopEverythingSkill;
use crate::skills::timer::TimerSkill;
use crate::skills::OrchestratorContext;
use radiobox_voice::PlaybackAction;

/// Bare "stop" must resolve to `playback_control(stop)` and must NOT be
/// claimed by the timer (`cancel_timer`) or stop-everything skills.
// spec: speech-understanding/bare-stop-matches-playback-control
#[tokio::test]
async fn bare_stop_claims_playback_control_not_cancel_timer_or_stop_everything() {
    let utt = Utterance::text("stop");

    let resolved = PlaybackControlSkill::match_regex(&utt).expect("playback regex must match 'stop'");
    assert!(
        matches!(resolved.playable, ResolvedPlayable::Playback(PlaybackAction::Stop)),
        "expected Playback(Stop), got {:?}",
        resolved.playable
    );

    let ctx = OrchestratorContext::new(ServerState::new(Config::test_default()).unwrap());
    assert!(
        TimerSkill::new().claim(&ctx, &utt).await.is_none(),
        "TimerSkill must NOT claim bare 'stop' (would be cancel_timer)"
    );
    assert!(
        StopEverythingSkill::new().claim(&ctx, &utt).await.is_none(),
        "StopEverythingSkill must NOT claim bare 'stop'"
    );
}
