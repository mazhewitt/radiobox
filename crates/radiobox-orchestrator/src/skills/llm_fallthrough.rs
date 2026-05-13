//! LLM-fallthrough skill — drives Gemma (via `ollama::chat`) with the
//! per-skill aggregated prompt + tools and dispatches whatever tool the
//! model picks. Wired as the [`SkillRouter`](super::SkillRouter)'s
//! fallthrough slot: every utterance that no closed-vocab skill claims
//! lands here.
//!
//! Slice S2.5 introduced the [`LlmAggregate`]: at construction the
//! fallthrough collects each registered skill's
//! `system_prompt_fragment()` and `tool_subset()` and caches the
//! assembled prompt + tools. `try_dispatch` calls `ollama::chat`
//! directly, bypassing `radiobox_voice::intent`.
//!
//! This file also owns `dispatch_resolved` — match on `ResolvedPlayable`
//! and delegate to the per-variant `dispatch_*` function. (Each skill's
//! variant handler lives alongside its closed-vocab `try_dispatch` in
//! `skills/<name>.rs`.)
//!
//! Naming history: this used to live inside `BbcSkill`. Once weather joined
//! the LLM-routed set (sixth non-BBC variant going through here) the
//! `BbcSkill::dispatch_resolved` name became misleading, so the dispatch
//! trampoline moved here and `BbcSkill` became a regex-only closed-vocab
//! skill for live-station phrasings.
//!
//! [`SkillRouter`]: super::SkillRouter

use async_trait::async_trait;
use radiobox_common::skill_prompts::{SHARED_FOOTER, SHARED_HEADER};
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillOutcome, Utterance,
};
use radiobox_voice::{ollama, resolve, tools, Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use serde_json::Value;

use super::shared::chime_override_for_stop;
use super::OrchestratorContext;

/// Pre-assembled LLM prompt + tools. Construction collects every
/// registered skill's `system_prompt_fragment()` + `tool_subset()` and
/// caches the joined prompt + flattened tool list. Read-only at runtime.
pub struct LlmAggregate {
    system_prompt: String,
    tools: Vec<Value>,
}

impl LlmAggregate {
    /// Build an aggregate from registered skills. Skills are visited in
    /// iteration order — registration order determines prompt-section
    /// ordering and tool-array ordering. Fragments are joined with
    /// `"\n\n"` between the shared header and shared footer.
    pub fn from_skills(skills: &[Box<dyn Skill<OrchestratorContext>>]) -> Self {
        let mut sections: Vec<String> = vec![SHARED_HEADER.to_string()];
        let mut tools: Vec<Value> = Vec::new();
        for skill in skills {
            if let Some(frag) = skill.system_prompt_fragment() {
                sections.push(frag.to_string());
            }
            tools.extend(skill.tool_subset());
        }
        sections.push(SHARED_FOOTER.to_string());
        Self {
            system_prompt: sections.join("\n\n"),
            tools,
        }
    }

    pub fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    pub fn tools(&self) -> &[Value] {
        &self.tools
    }
}

pub struct LlmFallthroughSkill {
    aggregate: LlmAggregate,
}

impl LlmFallthroughSkill {
    pub fn new(aggregate: LlmAggregate) -> Self {
        Self { aggregate }
    }

    pub fn aggregate(&self) -> &LlmAggregate {
        &self.aggregate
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
        let resolved = match resolve_via_llm(utt.clone(), &self.aggregate).await {
            Ok(r) => r,
            Err(err) => {
                let kind = classify_voice_error(&err);
                return Some(Err(SkillFailure::new(kind, err.to_string())));
            }
        };
        Some(dispatch_resolved(ctx, resolved, IntentVia::Llm).await)
    }
}

/// Drive the voice pipeline via `ollama::chat` directly using the
/// pre-assembled prompt + tools. Prefers transcript over audio when both
/// are present (text as primary signal, audio as a disambiguation channel
/// for ASR mistranscriptions); audio-only is the fallback for ASR-disabled
/// or ASR-failure hosts.
async fn resolve_via_llm(
    utt: Utterance,
    aggregate: &LlmAggregate,
) -> anyhow::Result<ResolvedCommand> {
    let text = (!utt.text.trim().is_empty()).then(|| utt.text);
    let input = Input {
        text,
        audio: utt.audio,
    };
    let cfg = VoiceConfig::default();
    let tool_call = ollama::chat(&input, &cfg, aggregate.system_prompt(), aggregate.tools()).await?;
    let command = tools::tool_call_to_command(&tool_call)?;
    let resolved = resolve::resolve(command)?;
    Ok(resolved)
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
