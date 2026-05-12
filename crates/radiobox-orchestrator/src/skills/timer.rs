//! TimerSkill — closed-vocab timer commands (start, cancel, pause, resume,
//! extend, query). Shadow implementation (S2 §4); production wiring lands
//! with §4.7. Delegates to `http::execute_voice_resolved_command`'s timer
//! branches via `dispatch_via_legacy`.

use radiobox_voice::skill::{
    Skill, SkillDispatchFuture, SkillMatch, SkillOutcome, Utterance,
};
use radiobox_voice::skill::IntentVia;
use radiobox_voice::{resolve::resolve as resolve_command, Command, ResolvedCommand};

use super::shared::dispatch_via_legacy;
use super::OrchestratorContext;
use crate::intent_regex;

#[derive(Debug, Clone)]
pub struct TimerMatch {
    pub resolved: ResolvedCommand,
}

pub struct TimerSkill;

impl TimerSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for TimerSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for TimerSkill {
    fn id(&self) -> &'static str {
        "timer"
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.is_empty() {
            return None;
        }
        let cmd = intent_regex::match_command(&utt.text)?;
        if !is_timer_command(&cmd) {
            return None;
        }
        let resolved = resolve_command(cmd).ok()?;
        Some(SkillMatch::new(TimerMatch { resolved }))
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            let Ok(payload) = m.downcast::<TimerMatch>() else {
                return SkillOutcome {
                    via: IntentVia::None,
                    result: serde_json::json!({
                        "error": "TimerSkill received an unexpected SkillMatch payload"
                    }),
                    confirmation: None,
                    activation_args: serde_json::Value::Null,
                };
            };
            dispatch_via_legacy(ctx, payload.resolved, IntentVia::Regex).await
        })
    }
}

fn is_timer_command(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::StartTimer { .. }
            | Command::CancelTimer { .. }
            | Command::PauseTimer { .. }
            | Command::ResumeTimer { .. }
            | Command::ExtendTimer { .. }
            | Command::QueryTimer { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_voice::ResolvedPlayable;

    #[test]
    fn try_match_recognises_set_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("set a five minute timer"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().expect("payload");
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::StartTimer { duration_secs: 300 }
        ));
    }

    #[test]
    fn try_match_recognises_cancel_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("cancel the timer"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().unwrap();
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::CancelTimer
        ));
    }

    #[test]
    fn try_match_recognises_query_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("how long left"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().unwrap();
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::QueryTimer
        ));
    }

    #[test]
    fn try_match_recognises_extend_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("add 5 minutes"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().unwrap();
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::ExtendTimer { delta_secs: 300 }
        ));
    }

    #[test]
    fn try_match_rejects_non_timer() {
        let skill = TimerSkill::new();
        assert!(skill.try_match(&Utterance::text("play radio 4")).is_none());
        assert!(skill.try_match(&Utterance::text("pause")).is_none());
        assert!(skill
            .try_match(&Utterance::text("stop everything"))
            .is_none());
    }

    #[test]
    fn skill_id_is_timer() {
        assert_eq!(TimerSkill::new().id(), "timer");
    }
}
