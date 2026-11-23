//! skill-routing: the wakeword path is unchanged by the leading j-word
//! normalisation. `wake_phrase::strip_wakeword` (the `source = "wakeword"`
//! branch of `/listen`) removes "hey jarvis, " and leaves the bare verb;
//! `normalise_utterance` must then be a no-op on it and
//! `PlaybackControlSkill` must still claim it as a stop.

use radiobox_voice::skill::{Skill, Utterance};
use radiobox_voice::{PlaybackAction, ResolvedPlayable};

use super::PlaybackControlSkill;
use crate::config::Config;
use crate::server::ServerState;
use crate::skills::shared::normalise_utterance;
use crate::skills::OrchestratorContext;
use crate::wake_phrase::{strip_wakeword, StripOutcome};

// spec: skill-routing/wakeword-path-is-unchanged-by-this-normalisation
#[tokio::test]
async fn wakeword_stripped_stop_is_unchanged_by_normalisation_and_claimed_by_playback_control() {
    let cfg = Config::test_default();
    let (outcome, _fuzzy) = strip_wakeword("hey jarvis, stop", &cfg.wake_phrase_strip_regex);
    assert_eq!(outcome, StripOutcome::Stripped("stop".to_string()));

    assert_eq!(normalise_utterance("stop"), "stop");

    let utt = Utterance::text("stop");
    let resolved = PlaybackControlSkill::match_regex(&utt).expect("playback regex must match 'stop'");
    assert!(
        matches!(resolved.playable, ResolvedPlayable::Playback(PlaybackAction::Stop)),
        "expected Playback(Stop), got {:?}",
        resolved.playable
    );

    let ctx = OrchestratorContext::new(ServerState::new(cfg).unwrap());
    assert!(
        PlaybackControlSkill::new().claim(&ctx, &utt).await.is_some(),
        "PlaybackControlSkill must claim the wakeword-stripped 'stop'"
    );
}
