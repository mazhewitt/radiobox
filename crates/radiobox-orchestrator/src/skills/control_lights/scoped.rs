//! The scoped-LLM near-miss path for the lights skill: the picker routed
//! an utterance here that the regex could not resolve, so gemma snaps the
//! room onto the configured zone roster and normalises the colour onto the
//! resolvable vocabulary, then dispatch runs through the shared strict
//! resolved path.

use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillOutcome, Utterance,
};
use radiobox_voice::{tools, Input, ResolvedPlayable, VoiceConfig};
use uuid::Uuid;

use super::dispatch::dispatch_lights_resolved;
use super::ControlLightsSkill;
use crate::skills::OrchestratorContext;

impl ControlLightsSkill {
    /// Scoped LLM dispatch for the picker-overlay near-miss path. Sends the
    /// live `control_lights_zone_set` schema (configured zones + colour
    /// vocabulary) and the snap/normalise prompt to gemma, then resolves
    /// and dispatches through [`dispatch_lights_resolved`]. An off-roster
    /// zone or off-vocabulary colour degrades to that path's strict
    /// UnknownEntity refusal — never a wrong action.
    pub(super) async fn dispatch_scoped(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Result<SkillOutcome, SkillFailure> {
        let input = Input::text(utt.text.clone());
        let cfg = VoiceConfig::for_intent();
        let scoped_tools = self.tool_subset();
        let scoped_prompt = control_lights_scoped_prompt();

        let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
        let intent_span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
            .attr("scope", "scoped")
            .attr("skill", self.id())
            .attr("model", cfg.model.as_str());
        // Entity extraction (zone/colour slots), not disambiguation, so
        // `think: false` to match the other scoped skills' latency budget.
        let chat_result = ollama::chat(&input, &cfg, &scoped_prompt, &scoped_tools, false).await;
        intent_span.end(chat_result.is_ok());

        let tool_call = match chat_result {
            Ok(c) => c,
            Err(err) => {
                return Err(SkillFailure::new(
                    classify_voice_error(&err),
                    err.to_string(),
                ))
            }
        };
        let command = tools::tool_call_to_command(&tool_call)
            .map_err(|e| SkillFailure::new(SkillFailureKind::Internal, e.to_string()))?;
        let resolved = radiobox_voice::resolve::resolve(command)
            .map_err(|e| resolve_error_to_skill_failure(&e))?;
        match &resolved.playable {
            ResolvedPlayable::ControlLightsZoneSet { .. } => {
                dispatch_lights_resolved(ctx, &resolved, IntentVia::Llm).await
            }
            other => Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("control_lights scoped dispatch resolved a non-lights tool: {other:?}"),
            )
            .with_tool("control_lights_zone_set")),
        }
    }
}

/// System prompt for the control_lights scoped LLM call (picker-routed
/// near-miss path). The behavioural instruction (snap rooms, normalise
/// colours) is the shared fragment; the live zone roster + colour
/// vocabulary travel in the tool schema. A short preamble forces a single
/// tool call so a near-miss never falls through to a prose refusal here.
fn control_lights_scoped_prompt() -> String {
    format!(
        "You control household lighting zones. Emit exactly one \
         `control_lights_zone_set` tool call for the request — never reply in prose. \
         Map the spoken room to the closest configured zone and the spoken colour to \
         the closest colour vocabulary entry, as instructed below. Always populate \
         `heard_text` with your verbatim transcription of the request.\n\n{}",
        radiobox_common::skill_prompts::CONTROL_LIGHTS_PROMPT_FRAGMENT
    )
}

/// Map a voice-pipeline error to a `SkillFailureKind` (Ollama reachability
/// vs internal). Mirrors the per-skill helper in `bbc.rs` / `weather/mod.rs`.
fn classify_voice_error(err: &anyhow::Error) -> SkillFailureKind {
    use radiobox_voice::VoiceError;
    if let Some(VoiceError::OllamaUnreachable { .. }) = err.downcast_ref::<VoiceError>() {
        SkillFailureKind::OllamaUnreachable
    } else {
        SkillFailureKind::Internal
    }
}

/// Map a `resolve` error to a `SkillFailure`. An unresolved entity becomes
/// a spoken UnknownEntity refusal (the model emitted a slot we can't map);
/// anything else is internal.
fn resolve_error_to_skill_failure(err: &anyhow::Error) -> SkillFailure {
    use radiobox_voice::VoiceError;
    if let Some(VoiceError::UnresolvedEntity { tool, .. }) = err.downcast_ref::<VoiceError>() {
        return SkillFailure::new(SkillFailureKind::UnknownEntity, err.to_string())
            .with_tool(*tool);
    }
    SkillFailure::new(SkillFailureKind::Internal, err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picker-overlay scoped prompt must force a single tool call (so a
    /// near-miss never falls through to a prose refusal on the scoped path)
    /// and carry the snap/normalise instruction. Guards the fix for the
    /// picker route hitting the regex `dispatch` guard on a near-miss.
    #[test]
    fn scoped_prompt_forces_tool_call_and_carries_normalise_instruction() {
        let p = control_lights_scoped_prompt();
        assert!(p.contains("control_lights_zone_set"), "names the tool");
        assert!(p.contains("exactly one"), "forces a single tool call");
        assert!(
            p.contains("closest configured zone"),
            "carries the zone-snap instruction"
        );
        assert!(
            p.contains("closest colour vocabulary entry") || p.contains("CLOSEST entry"),
            "carries the colour-normalise instruction"
        );
        assert!(
            p.contains("heard_text"),
            "instructs the model to populate the required heard_text slot"
        );
    }
}
