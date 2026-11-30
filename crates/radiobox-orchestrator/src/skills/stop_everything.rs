//! StopEverythingSkill — `stop everything`. Cancels any running timer,
//! silences an active chime, stops resolver playback, pauses Spotify when
//! librespot reports it playing. Owns its dispatch
//! directly. Failure is silent (`SkillFailure::silent()`).
//!
//! The claim regex is `^stop everything$` (fully anchored exact match),
//! so no other skill's regex can shadow it. The manifest's `before` is
//! empty — registration order is irrelevant.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_common::skill_prompts::{stop_everything_tools, STOP_EVERYTHING_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::{json, Value};

use super::shared::normalise_utterance;
use super::OrchestratorContext;
use crate::resolve;

static STOP_EVERYTHING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^stop everything$").unwrap());

pub struct StopEverythingSkill;

impl StopEverythingSkill {
    pub fn new() -> Self {
        Self
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        if !STOP_EVERYTHING_RE.is_match(&normalised) {
            return None;
        }
        Some(ResolvedCommand {
            playable: ResolvedPlayable::StopEverything,
            heard_text: utt.text.trim().to_string(),
        })
    }
}

impl Default for StopEverythingSkill {
    fn default() -> Self {
        Self::new()
    }
}

static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: Some(5),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for StopEverythingSkill {
    fn id(&self) -> &'static str {
        "stop-everything"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        Some(dispatch_stop_everything(ctx, &resolved, IntentVia::Regex).await)
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(STOP_EVERYTHING_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        stop_everything_tools()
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
    super::shopping_item_gate::spoken_stop(ctx);
    // voice-timers §8.2 — emergency disable.
    if !ctx.state.config.timers_enabled {
        return Ok(SkillOutcome {
            reply_text: None,
            via,
            tool: Some("stop_everything".to_string()),
            result: json!({
                "command": "stop_everything",
                "state": "feature_disabled",
                "reason": "RADIOBOX_TIMERS_ENABLED=false on this host",
            }),
            confirmation: None,
            activation_args: super::shared::activation_args_for(resolved),
            attributed_skill: Some("stop-everything"),
            follow_up: None,
        });
    }

    // Cancel every timer + silence chime + stop resolver. Failures of the
    // resolver stop are logged but not surfaced — "stop" is silent on
    // failure (the user wants a quiet outcome, not a complaint).
    let prev = ctx.state.timer_service.cancel_all();
    // Panic verb drains the fire queue too (plain "stop" never does).
    ctx.state.chime.silence_all().await;
    if let Err(err) = resolve::stop(ctx.state.config.as_ref()).await {
        tracing::warn!(error = %err, "panic verb: resolver stop failed");
    }
    // Spotify can play on the Radiobox whatever the current provider (e.g.
    // started from a phone while a BBC stream plays). Pause it only when
    // librespot reports it playing — no Web API call otherwise — and aim at
    // the played device so a session moved to a phone is left alone.
    if ctx.state.spotify_client.activity.is_playing() {
        if let Err(err) = ctx.state.spotify_client.pause_played_device().await {
            tracing::warn!(error = ?err, "panic verb: spotify pause failed");
        }
    }
    // Playback intent: the user said "stop everything" — durable
    // intent until they ask for play/resume again. No auto resume on
    // the next listen window.
    ctx.state.conversation.note_user_stopped().await;

    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("stop_everything".to_string()),
        result: json!({
            "command": "stop_everything",
            "cancelled_timer": !prev.is_empty(),
            "cancelled_timer_count": prev.len(),
        }),
        // "Stopped everything." spoken through the confirmation seam
        // (canned WAV via /play-canned, Piper fallback) — same path as timer.
        confirmation: Some(crate::timer::ack_stopped_everything().into_confirmation()),
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("stop-everything"),
        follow_up: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_voice::ResolvedPlayable;

    #[test]
    fn matches_stop_everything() {
        let resolved =
            StopEverythingSkill::match_regex(&Utterance::text("stop everything")).expect("match");
        assert!(matches!(
            resolved.playable,
            ResolvedPlayable::StopEverything
        ));
    }

    #[test]
    fn does_not_match_bare_stop() {
        assert!(StopEverythingSkill::match_regex(&Utterance::text("stop")).is_none());
    }

    #[test]
    fn does_not_match_stop_the_timer() {
        assert!(StopEverythingSkill::match_regex(&Utterance::text("stop the timer")).is_none());
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(StopEverythingSkill::new().id(), "stop-everything");
    }
}
