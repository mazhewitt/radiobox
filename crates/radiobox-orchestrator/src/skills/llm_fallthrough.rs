//! LLM-fallthrough skill — drives `radiobox_voice::intent` (Gemma) and
//! dispatches whatever tool the model picks. Wired as the
//! [`SkillRouter`](super::SkillRouter)'s fallthrough slot: every utterance
//! that no closed-vocab skill claims lands here.
//!
//! This file owns:
//! - `resolve_via_llm` — text/audio Utterance → `radiobox_voice::intent`.
//! - `dispatch_resolved` — match on `ResolvedPlayable` and delegate to the
//!   per-variant `dispatch_*` function. (Each skill's variant handler lives
//!   alongside its closed-vocab `try_dispatch` in `skills/<name>.rs`.)
//!
//! Naming history: this used to live inside `BbcSkill`. Once weather joined
//! the LLM-routed set (sixth non-BBC variant going through here) the
//! `BbcSkill::dispatch_resolved` name became misleading, so the dispatch
//! trampoline moved here and `BbcSkill` became a regex-only closed-vocab
//! skill for live-station phrasings.
//!
//! [`SkillRouter`]: super::SkillRouter

use async_trait::async_trait;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillOutcome, Utterance,
};
use radiobox_voice::{Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};

use super::shared::chime_override_for_stop;
use super::OrchestratorContext;

pub struct LlmFallthroughSkill;

impl LlmFallthroughSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for LlmFallthroughSkill {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for LlmFallthroughSkill {
    fn id(&self) -> &'static str {
        "llm_fallthrough"
    }

    /// Always returns `Some` — this is the router's fallthrough slot.
    /// Either Gemma picks a tool and we dispatch it, or Gemma errors and
    /// we surface that as a `SkillFailure`.
    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = match resolve_via_llm(utt.clone()).await {
            Ok(r) => r,
            Err(err) => {
                let kind = classify_voice_error(&err);
                return Some(Err(SkillFailure::new(kind, err.to_string())));
            }
        };
        Some(dispatch_resolved(ctx, resolved, IntentVia::Llm).await)
    }
}

/// Drive the voice pipeline. Prefer transcript over audio when both are
/// present (text as primary signal, audio as a disambiguation channel for
/// ASR mistranscriptions); audio-only is the fallback for ASR-disabled or
/// ASR-failure hosts.
pub(super) async fn resolve_via_llm(utt: Utterance) -> anyhow::Result<ResolvedCommand> {
    let text = (!utt.text.trim().is_empty()).then(|| utt.text);
    let input = Input {
        text,
        audio: utt.audio,
    };
    let cfg = VoiceConfig::default();
    radiobox_voice::intent(input, &cfg).await
}

/// Dispatch a `ResolvedCommand` to the per-variant handler. Used by both
/// `LlmFallthroughSkill::try_dispatch` (LLM-routed, `via=Llm`) and by
/// callers that have a regex-matched `ResolvedCommand` they want to route
/// through the same machinery (`via=Regex`).
pub(super) async fn dispatch_resolved(
    ctx: &OrchestratorContext,
    resolved: ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(outcome) = chime_override_for_stop(ctx, &resolved).await {
        return Ok(outcome);
    }

    match &resolved.playable {
        ResolvedPlayable::LiveStation(_) => {
            super::bbc::dispatch_live_station(ctx, &resolved, via).await
        }
        ResolvedPlayable::Audio(_) => super::bbc::dispatch_audio(ctx, &resolved, via).await,
        ResolvedPlayable::Search(_) => super::bbc::dispatch_search(ctx, &resolved, via).await,
        ResolvedPlayable::Playback(_) => {
            super::playback_control::dispatch_playback(ctx, &resolved, via).await
        }
        ResolvedPlayable::NowPlaying => {
            super::now_playing::dispatch_now_playing(ctx, &resolved, via).await
        }
        ResolvedPlayable::AddToShoppingList(_) => {
            super::shopping_list::dispatch_shopping_list(ctx, &resolved, via).await
        }
        ResolvedPlayable::StartTimer { .. }
        | ResolvedPlayable::CancelTimer
        | ResolvedPlayable::PauseTimer
        | ResolvedPlayable::ResumeTimer
        | ResolvedPlayable::ExtendTimer { .. }
        | ResolvedPlayable::QueryTimer => super::timer::dispatch_timer(ctx, &resolved, via).await,
        ResolvedPlayable::StopEverything => {
            super::stop_everything::dispatch_stop_everything(ctx, &resolved, via).await
        }
        ResolvedPlayable::WeatherQuery { .. } => {
            super::weather::dispatch_weather(ctx, &resolved, via).await
        }
    }
}

fn classify_voice_error(err: &anyhow::Error) -> SkillFailureKind {
    use radiobox_voice::VoiceError;
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        match voice_error {
            VoiceError::OllamaUnreachable { .. } => SkillFailureKind::OllamaUnreachable,
            _ => SkillFailureKind::Internal,
        }
    } else {
        SkillFailureKind::Internal
    }
}
