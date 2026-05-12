//! PlaybackControlSkill — bare playback verbs (pause, stop, resume, next,
//! louder/quieter). Shadow implementation (S2 §4); production wiring lands
//! with §4.7.

use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillFailure, SkillFailureKind, SkillMatch, Utterance,
};
use radiobox_voice::{resolve::resolve as resolve_command, Command, ResolvedCommand};

use super::shared::{chime_override_for_stop, dispatch_via_legacy};
use super::OrchestratorContext;
use crate::intent_regex;

#[derive(Debug, Clone)]
pub struct PlaybackMatch {
    pub resolved: ResolvedCommand,
}

pub struct PlaybackControlSkill;

impl PlaybackControlSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for PlaybackControlSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for PlaybackControlSkill {
    fn id(&self) -> &'static str {
        "playback-control"
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.is_empty() {
            return None;
        }
        let cmd = intent_regex::match_command(&utt.text)?;
        if !matches!(cmd, Command::PlaybackControl { .. }) {
            return None;
        }
        let resolved = resolve_command(cmd).ok()?;
        Some(SkillMatch::new(PlaybackMatch { resolved }))
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            let payload = m.downcast::<PlaybackMatch>().map_err(|_| {
                SkillFailure::new(
                    SkillFailureKind::Internal,
                    "PlaybackControlSkill received an unexpected SkillMatch payload",
                )
            })?;

            if let Some(outcome) = chime_override_for_stop(ctx, &payload.resolved).await {
                return Ok(outcome);
            }
            dispatch_via_legacy(ctx, payload.resolved, IntentVia::Regex).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_voice::{PlaybackAction, ResolvedPlayable};

    fn match_action(text: &str) -> PlaybackAction {
        let skill = PlaybackControlSkill::new();
        let m = skill.try_match(&Utterance::text(text)).expect("match");
        let p = m.downcast_ref::<PlaybackMatch>().expect("payload");
        match &p.resolved.playable {
            ResolvedPlayable::Playback(a) => *a,
            other => panic!("expected Playback, got {:?}", other),
        }
    }

    #[test]
    fn pause_resume_stop() {
        assert_eq!(match_action("pause"), PlaybackAction::Pause);
        assert_eq!(match_action("resume"), PlaybackAction::Resume);
        assert_eq!(match_action("stop"), PlaybackAction::Stop);
    }

    #[test]
    fn next_louder_quieter() {
        assert_eq!(match_action("next"), PlaybackAction::Next);
        assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("quieter"), PlaybackAction::VolumeDown);
    }

    #[test]
    fn rejects_non_playback() {
        let skill = PlaybackControlSkill::new();
        assert!(skill.try_match(&Utterance::text("play radio 4")).is_none());
        assert!(skill
            .try_match(&Utterance::text("set a five minute timer"))
            .is_none());
        assert!(skill
            .try_match(&Utterance::text("stop everything"))
            .is_none());
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(PlaybackControlSkill::new().id(), "playback-control");
    }
}
