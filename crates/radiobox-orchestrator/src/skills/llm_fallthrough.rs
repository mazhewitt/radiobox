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
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{
    ollama, resolve, tools, Input, ResolvedCommand, ResolvedPlayable, VoiceConfig,
};
use serde_json::Value;
use uuid::Uuid;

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
    /// Build an aggregate from skills in the order they appear. Production
    /// code should prefer [`LlmAggregate::from_registry`] which derives
    /// the order from each skill's `manifest().aggregator_order`; this
    /// vector-based constructor stays as a convenience for tests that
    /// hand-roll a skill list.
    pub fn from_skills(skills: &[Box<dyn Skill<OrchestratorContext>>]) -> Self {
        let refs: Vec<&dyn Skill<OrchestratorContext>> =
            skills.iter().map(|s| s.as_ref()).collect();
        Self::from_skill_refs(&refs)
    }

    /// Reference-based constructor used by `LlmAggregate::from_registry`,
    /// so the aggregator can read the registry's already-owned skills in
    /// `aggregator_order` without cloning or re-instantiating them.
    pub fn from_skill_refs(skills: &[&dyn Skill<OrchestratorContext>]) -> Self {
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

    /// Build an aggregate from a registry, visiting skills in their
    /// declared `aggregator_order`. The registry borrows the skills; we
    /// only need read access to `system_prompt_fragment` + `tool_subset`,
    /// both of which are static.
    pub fn from_registry(registry: &super::SkillRegistry) -> Self {
        let skills: Vec<&dyn Skill<OrchestratorContext>> = registry
            .aggregator_skills_in_order()
            .into_iter()
            .map(|b| b.as_ref())
            .collect();
        Self::from_skill_refs(&skills)
    }

    pub fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    pub fn tools(&self) -> &[Value] {
        &self.tools
    }

    /// Snapshot of the static prefix for the recurring Ollama warm, so the
    /// warm renders the same template prefix as `try_dispatch`'s
    /// `ollama::chat` and the runner's prefix cache serves the live turn.
    pub fn warm_prefix(&self) -> ollama::WarmPrefix {
        ollama::WarmPrefix {
            system_prompt: self.system_prompt.clone(),
            tools: self.tools.clone(),
        }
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

/// LlmFallthroughSkill occupies the registry's separate `.fallthrough(..)`
/// slot — it is not in the dispatch list, the picker advertised set, or
/// the aggregator union (it *is* the aggregator). The manifest exists for
/// uniformity but the registry treats this skill distinctly.
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: false,
    aggregator_order: None,
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for LlmFallthroughSkill {
    fn id(&self) -> &'static str {
        "llm_fallthrough"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    /// Always returns `Some` — this is the router's fallthrough slot.
    /// Either Gemma picks a tool and we dispatch it, or Gemma errors and
    /// we surface that as a `SkillFailure`.
    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let (resolved, salvaged) = match resolve_via_llm(utt.clone(), &self.aggregate).await {
            Ok(r) => r,
            Err(err) => return Some(Err(voice_pipeline_error_to_skill_failure(&err))),
        };
        Some(dispatch_resolved(ctx, resolved, IntentVia::Llm, salvaged).await)
    }
}

/// Drive the voice pipeline via `ollama::chat` directly using the
/// pre-assembled prompt + tools. Text-only: the LLM receives the ASR
/// transcript carried on `utt.text`.
async fn resolve_via_llm(
    utt: Utterance,
    aggregate: &LlmAggregate,
) -> anyhow::Result<(ResolvedCommand, bool)> {
    // `voice.intent` span: the orchestrator runtime bypasses
    // `radiobox_voice::intent` (which used to wrap this whole flow) and
    // calls `ollama::chat` directly with the cached aggregate. Emit the
    // span here so observability + tests see the same boundary they did
    // pre-refactor.
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let cfg = VoiceConfig::for_intent();
    let mut span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
        .attr("scope", "aggregator")
        .attr("model", cfg.model.as_str());

    let input = Input::text(utt.text);
    let result = async {
        // Aggregator runs under `ollama::AGGREGATOR_THINK` (false since
        // 2026-07: think:true blew the 10 s intent deadline on ~half of
        // prod fallthrough calls — see the constant's doc). Disambiguation
        // quality is held by prompt rules + the corpus-replay gate instead
        // of chain-of-thought.
        let tool_call = ollama::chat(
            &input,
            &cfg,
            aggregate.system_prompt(),
            aggregate.tools(),
            ollama::AGGREGATOR_THINK,
        )
        .await?;
        // `salvaged-state-change-announce-undo`: carry the low-trust
        // provenance flag alongside the resolved command so a
        // state-changing timer dispatch downstream can gate its
        // confirmation on it.
        let salvaged = tool_call.salvaged;
        let command = tools::tool_call_to_command(&tool_call)?;
        let resolved = resolve::resolve(command)?;
        Ok::<_, anyhow::Error>((resolved, salvaged))
    }
    .await;
    // Mark deadline fires distinctly so Loki can tell a runaway generation
    // cut off by `for_intent()`'s deadline from other LLM failures
    // (voice-turn-mixup #03).
    if let Err(err) = &result {
        if let Some(radiobox_voice::VoiceError::OllamaUnreachable { source, .. }) =
            err.downcast_ref::<radiobox_voice::VoiceError>()
        {
            if source.is_timeout() {
                span.set_attr("deadline_exceeded", true);
            }
        }
    }
    // `salvaged-state-change-announce-undo`: mirror `TimerSkill::dispatch`'s
    // scoped path — record the low-trust provenance flag on the SAME
    // `voice.intent` span shape (`scope` differs: "aggregator" here vs
    // "scoped" there) so the nightly audit (issue 06) can join on
    // `state_change.salvaged` across both routes a salvaged `start_timer`
    // can arrive through.
    let salvaged = result.as_ref().map(|(_, s)| *s).unwrap_or(false);
    span.set_attr("state_change.salvaged", salvaged);
    span.end(result.is_ok());
    result
}

/// Dispatch a `ResolvedCommand` to the per-variant handler. Used by both
/// `LlmFallthroughSkill::try_dispatch` (LLM-routed, `via=Llm`) and by
/// callers that have a regex-matched `ResolvedCommand` they want to route
/// through the same machinery (`via=Regex`).
pub(super) async fn dispatch_resolved(
    ctx: &OrchestratorContext,
    resolved: ResolvedCommand,
    via: IntentVia,
    salvaged: bool,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(outcome) = chime_override_for_stop(ctx, &resolved).await {
        return Ok(outcome);
    }

    match &resolved.playable {
        ResolvedPlayable::LiveStation(_) => {
            super::bbc::dispatch_live_station(ctx, &resolved, via).await
        }
        ResolvedPlayable::Audio { .. } => super::bbc::dispatch_audio(ctx, &resolved, via).await,
        ResolvedPlayable::ListEpisodes { .. } => {
            super::bbc::dispatch_list_episodes(ctx, &resolved, via).await
        }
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
        | ResolvedPlayable::QueryTimer => {
            super::timer::dispatch_timer(ctx, &resolved, via, salvaged).await
        }
        ResolvedPlayable::StopEverything => {
            super::stop_everything::dispatch_stop_everything(ctx, &resolved, via).await
        }
        ResolvedPlayable::WeatherQuery { .. } => {
            super::weather::dispatch::dispatch_weather(ctx, &resolved, via).await
        }
        ResolvedPlayable::PlaySpotify { .. } => {
            super::spotify::aggregator::dispatch_play_spotify(ctx, &resolved, via).await
        }
        ResolvedPlayable::Calculate { .. } | ResolvedPlayable::Convert { .. } => {
            super::maths::dispatch_maths_resolved(ctx, &resolved, via).await
        }
        ResolvedPlayable::WasteCollectionQuery { .. } => {
            super::waste_collection::dispatch::dispatch_waste_resolved(ctx, &resolved, via).await
        }
        ResolvedPlayable::ControlLightsZoneSet { .. } => {
            super::control_lights::dispatch::dispatch_lights_resolved(ctx, &resolved, via).await
        }
        ResolvedPlayable::Help { .. } => super::help::dispatch_help(ctx, &resolved, via).await,
    }
}

/// Classify any error raised between `ollama::chat` and `resolve::resolve`
/// during the aggregator fallthrough path. `UnresolvedEntity` is the typed
/// "station name we don't recognise" case — surfaces as `UnknownEntity`
/// (HTTP 404) with the tool name carried over so the response envelope
/// reports it. Other typed `VoiceError`s map per-variant; anything else
/// falls back to `Internal`.
fn voice_pipeline_error_to_skill_failure(err: &anyhow::Error) -> SkillFailure {
    use radiobox_voice::VoiceError;
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        match voice_error {
            VoiceError::OllamaUnreachable { .. } => {
                SkillFailure::new(SkillFailureKind::OllamaUnreachable, err.to_string())
            }
            VoiceError::UnresolvedEntity { tool, .. } => {
                SkillFailure::new(SkillFailureKind::UnknownEntity, err.to_string()).with_tool(*tool)
            }
            _ => SkillFailure::new(SkillFailureKind::Internal, err.to_string()),
        }
    } else {
        SkillFailure::new(SkillFailureKind::Internal, err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_common::span::{test_capture_start, test_capture_take};

    /// Characterisation of the aggregator's `voice.intent` span — the full
    /// attr set it emits today, pinned before any migration onto
    /// `skills::scoped_extract` (issue 03). The aggregator span differs
    /// from the scoped one on every axis: `scope=aggregator`, NO `skill`
    /// attr, and `state_change.salvaged` always present (the scoped path
    /// only records it for timer).
    #[tokio::test]
    async fn aggregator_voice_intent_span_attrs() {
        // Port 1 is reserved and refuses instantly: the chat RPC fails
        // without a fixture server, which is all this test needs.
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        test_capture_start();
        let aggregate = LlmAggregate::from_skills(&[]);
        let result = resolve_via_llm(Utterance::text("what's the weather"), &aggregate).await;
        let lines = test_capture_take();
        // Deliberately NOT removed: sibling tests in this binary set the same
        // value and run concurrently; a removal landing mid-chat would send
        // one of them to the real default URL (a live laptop Ollama).

        assert!(result.is_err(), "unreachable ollama must surface the error");
        let span = lines
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["stage"] == "voice.intent")
            .unwrap_or_else(|| panic!("no voice.intent span emitted; lines={lines:?}"));
        assert_eq!(span["attrs"]["scope"], "aggregator", "span: {span}");
        assert!(span["attrs"]["model"].is_string(), "span: {span}");
        assert!(
            span["attrs"]["skill"].is_null(),
            "the aggregator names no owning skill: {span}"
        );
        assert_eq!(
            span["attrs"]["state_change.salvaged"],
            false,
            "the provenance attr rides on the emitted span: {span}"
        );
        assert!(
            span["attrs"]["deadline_exceeded"].is_null(),
            "a refused connection is not a deadline: {span}"
        );
        assert_eq!(
            span["ok"], false,
            "chat failed, so the span is not ok: {span}"
        );
    }

    /// The aggregator classifier's one non-`Internal`, non-transport
    /// mapping: an unrecognised station is a spoken `UnknownEntity` that
    /// carries the tool name into the response envelope.
    #[test]
    fn unresolved_entity_is_unknown_entity_with_the_tool_name() {
        let err: anyhow::Error = radiobox_voice::VoiceError::UnresolvedEntity {
            kind: "station",
            name: "radio nowhere".to_string(),
            tool: "play_live_station",
        }
        .into();
        let failure = voice_pipeline_error_to_skill_failure(&err);
        assert_eq!(failure.kind, SkillFailureKind::UnknownEntity);
        assert_eq!(failure.tool.as_deref(), Some("play_live_station"));
    }
}
