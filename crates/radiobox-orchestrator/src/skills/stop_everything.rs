//! StopEverythingSkill — `stop everything`. Register **before** any other
//! skill so the phrase never gets shadowed by `stop` matching playback or
//! `stop the timer` matching the timer regex.
//!
//! Shadow implementation (S2 §4); production wiring lands with §4.7.

use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillMatch, SkillOutcome, Utterance,
};
use radiobox_voice::{resolve::resolve as resolve_command, Command, ResolvedCommand};

use super::shared::dispatch_via_legacy;
use super::OrchestratorContext;
use crate::intent_regex;

#[derive(Debug, Clone)]
pub struct StopEverythingMatch {
    pub resolved: ResolvedCommand,
}

pub struct StopEverythingSkill;

impl StopEverythingSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for StopEverythingSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for StopEverythingSkill {
    fn id(&self) -> &'static str {
        "stop-everything"
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.is_empty() {
            return None;
        }
        let cmd = intent_regex::match_command(&utt.text)?;
        if !matches!(cmd, Command::StopEverything { .. }) {
            return None;
        }
        let resolved = resolve_command(cmd).ok()?;
        Some(SkillMatch::new(StopEverythingMatch { resolved }))
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            let Ok(payload) = m.downcast::<StopEverythingMatch>() else {
                return SkillOutcome {
                    via: IntentVia::None,
                    result: serde_json::json!({
                        "error": "StopEverythingSkill received an unexpected SkillMatch payload"
                    }),
                    confirmation: None,
                    activation_args: serde_json::Value::Null,
                };
            };
            dispatch_via_legacy(ctx, payload.resolved, IntentVia::Regex).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_voice::ResolvedPlayable;

    #[test]
    fn matches_stop_everything() {
        let skill = StopEverythingSkill::new();
        let m = skill
            .try_match(&Utterance::text("stop everything"))
            .expect("match");
        let p = m.downcast_ref::<StopEverythingMatch>().unwrap();
        assert!(matches!(p.resolved.playable, ResolvedPlayable::StopEverything));
    }

    #[test]
    fn does_not_match_bare_stop() {
        let skill = StopEverythingSkill::new();
        assert!(skill.try_match(&Utterance::text("stop")).is_none());
    }

    #[test]
    fn does_not_match_stop_the_timer() {
        let skill = StopEverythingSkill::new();
        assert!(skill
            .try_match(&Utterance::text("stop the timer"))
            .is_none());
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(StopEverythingSkill::new().id(), "stop-everything");
    }
}
