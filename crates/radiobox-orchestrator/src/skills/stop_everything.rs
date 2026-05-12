//! StopEverythingSkill — `stop everything`. Cancels any running timer,
//! silences an active chime, stops resolver playback. Owns its dispatch
//! directly. Failure is silent (`SkillFailure::silent()`).
//!
//! Register **before** any other skill so the phrase never gets shadowed
//! by `stop` matching playback or `stop the timer` matching the timer
//! regex.

use std::sync::LazyLock;

use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillFailure, SkillFailureKind, SkillMatch,
    SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::json;

use super::shared::normalise_utterance;
use super::OrchestratorContext;
use crate::resolve;

static STOP_EVERYTHING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^stop everything$").unwrap());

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
        let normalised = normalise_utterance(&utt.text);
        if !STOP_EVERYTHING_RE.is_match(&normalised) {
            return None;
        }
        Some(SkillMatch::new(StopEverythingMatch {
            resolved: ResolvedCommand {
                playable: ResolvedPlayable::StopEverything,
                heard_text: utt.text.trim().to_string(),
            },
        }))
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            let payload = m.downcast::<StopEverythingMatch>().map_err(|_| {
                SkillFailure::new(
                    SkillFailureKind::Internal,
                    "StopEverythingSkill received an unexpected SkillMatch payload",
                )
                .silent()
            })?;
            dispatch_stop_everything(ctx, &payload.resolved, IntentVia::Regex).await
        })
    }
}

/// Dispatch a pre-resolved stop-everything command. Exposed so `BbcSkill`
/// can call it when the LLM returns `stop_everything` from open-vocab
/// audio.
pub(crate) async fn dispatch_stop_everything(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    // voice-timers §8.2 — emergency disable.
    if !ctx.state.config.timers_enabled {
        return Ok(SkillOutcome {
            via,
            tool: Some("stop_everything".to_string()),
            result: json!({
                "command": "stop_everything",
                "state": "feature_disabled",
                "reason": "RADIOBOX_TIMERS_ENABLED=false on this host",
            }),
            confirmation: None,
            activation_args: super::shared::activation_args_for(resolved),
            should_unpause_after: false,
        });
    }

    // Cancel timer + silence chime + stop resolver. Failures of the
    // resolver stop are logged but not surfaced — "stop" is silent on
    // failure (the user wants a quiet outcome, not a complaint).
    let prev = ctx.state.timer_service.cancel();
    if ctx.state.chime.is_active() {
        ctx.state.chime.silence().await;
    }
    if let Err(err) = resolve::stop(ctx.state.config.as_ref()).await {
        tracing::warn!(error = %err, "panic verb: resolver stop failed");
    }

    Ok(SkillOutcome {
        via,
        tool: Some("stop_everything".to_string()),
        result: json!({
            "command": "stop_everything",
            "cancelled_timer": prev.is_some(),
            "canned_ack": "stopped-everything.wav",
        }),
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        should_unpause_after: false,
    })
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
