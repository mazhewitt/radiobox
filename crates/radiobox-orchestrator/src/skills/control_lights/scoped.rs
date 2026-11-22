//! The scoped-LLM near-miss path for the lights skill: the picker routed
//! an utterance here that the regex could not resolve, so gemma snaps the
//! room onto the configured zone roster and normalises the colour onto the
//! resolvable vocabulary, then dispatch runs through the shared strict
//! resolved path.

use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedPlayable, VoiceError};

use super::dispatch::dispatch_lights_resolved;
use super::ControlLightsSkill;
use crate::skills::scoped_extract::{classify_voice_error, scoped_extract};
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
        // The shared scoped-call block (span + chat + command + resolve)
        // lives in `skills::scoped_extract`. Lights' divergence is the
        // ERROR policy, kept in `map_scoped_error` below.
        let resolved = scoped_extract(
            self.id(),
            &control_lights_scoped_prompt(),
            &self.tool_subset(),
            &utt.text,
        )
        .await
        .map_err(map_scoped_error)?;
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

/// Lights' error policy over the shared helper's single `Result`, which
/// covers all three extraction steps. Equivalent to the per-step split
/// this skill used to write by hand, because each `VoiceError` variant is
/// constructed in exactly one step:
/// - `UnresolvedEntity` — only `radiobox_voice::resolve` — keeps lights'
///   divergence: a spoken `UnknownEntity` refusal naming the tool
///   ([`resolve_error_to_skill_failure`]).
/// - `OllamaUnreachable` / `NoToolCall` — only `radiobox_voice::ollama`,
///   i.e. the chat step, which used the (identical) shared
///   [`classify_voice_error`]: `OllamaUnreachable` keeps its own kind,
///   `NoToolCall` is `Internal`.
/// - `UnknownTool` / `MissingArgument` / `BadArgument` — only
///   `radiobox_voice::tools`, i.e. `tool_call_to_command`, which mapped
///   to `Internal`; the shared classifier gives the same.
fn map_scoped_error(err: anyhow::Error) -> SkillFailure {
    if let Some(VoiceError::UnresolvedEntity { .. }) = err.downcast_ref::<VoiceError>() {
        return resolve_error_to_skill_failure(&err);
    }
    SkillFailure::new(classify_voice_error(&err), err.to_string())
}

/// Map a `resolve` error to a `SkillFailure`. An unresolved entity becomes
/// a spoken UnknownEntity refusal (the model emitted a slot we can't map);
/// anything else is internal.
fn resolve_error_to_skill_failure(err: &anyhow::Error) -> SkillFailure {
    if let Some(VoiceError::UnresolvedEntity { tool, .. }) = err.downcast_ref::<VoiceError>() {
        return SkillFailure::new(SkillFailureKind::UnknownEntity, err.to_string())
            .with_tool(*tool);
    }
    SkillFailure::new(SkillFailureKind::Internal, err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_voice::skill::Claim;

    use super::super::intent::match_intent;
    use super::super::tests_common::{fixture_zone, lights_ctx, runtime_with};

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

    /// Characterisation: an unreachable intent model on the near-miss
    /// scoped path surfaces `OllamaUnreachable` (post_listen speaks a
    /// kind-specific phrase for it), not the generic `Internal`. Pins the
    /// behaviour across the migration onto the shared `scoped_extract`
    /// helper, whose single `Result` covers chat + command + resolve.
    #[tokio::test]
    async fn scoped_path_unreachable_ollama_keeps_its_own_kind() {
        // Port 1 is reserved and refuses instantly, so the chat RPC fails
        // without a fixture server. Deliberately NOT removed afterwards:
        // sibling tests in this binary set the same value concurrently.
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        let utt = Utterance::text("make the snug lamps aubergine");
        let probe = runtime_with(vec![(vec!["kitchen"], fixture_zone("kitchen").0)]);
        assert!(
            match_intent(&probe, &utt.text).is_none(),
            "fixture must miss the regex or the test never reaches the scoped path"
        );
        let skill = ControlLightsSkill::new(std::sync::Arc::new(probe));
        let ctx = lights_ctx(runtime_with(vec![(
            vec!["kitchen"],
            fixture_zone("kitchen").0,
        )]));

        let err = skill
            .dispatch(&ctx, &utt, Claim::empty())
            .await
            .expect_err("an unreachable intent model fails the scoped dispatch");

        assert_eq!(err.kind, SkillFailureKind::OllamaUnreachable, "err: {err:?}");
    }

    /// Lights' named divergence (`light-control` "LLM emits a zone that is
    /// not configured" / "un-normalised colour word degrades to a safe
    /// spoken refusal"): an `UnresolvedEntity` out of the resolve step is a
    /// SPOKEN `UnknownEntity` refusal carrying the tool name — not the
    /// `Internal` the shared classifier would give it.
    #[test]
    fn unresolved_entity_is_a_spoken_unknown_entity_refusal() {
        let err: anyhow::Error = VoiceError::UnresolvedEntity {
            kind: "zone",
            name: "snug".to_string(),
            tool: "control_lights_zone_set",
            heard_text: String::new(),
        }
        .into();

        let failure = resolve_error_to_skill_failure(&err);

        assert_eq!(failure.kind, SkillFailureKind::UnknownEntity);
        assert_eq!(failure.tool.as_deref(), Some("control_lights_zone_set"));
        assert!(failure.message.contains("snug"), "message: {failure:?}");
    }

    /// The other three arms of [`map_scoped_error`], pinned against the
    /// per-step mapping they replace: a chat-step `NoToolCall` and a
    /// `tool_call_to_command` argument error are both terminal-internal.
    #[test]
    fn non_entity_extraction_errors_stay_internal() {
        for err in [
            anyhow::Error::from(VoiceError::NoToolCall {
                reply: "sorry, what?".to_string(),
            }),
            anyhow::Error::from(VoiceError::MissingArgument {
                tool: "control_lights_zone_set".to_string(),
                arg: "heard_text".to_string(),
            }),
            anyhow::anyhow!("not a VoiceError at all"),
        ] {
            let message = err.to_string();
            let failure = map_scoped_error(err);
            assert_eq!(failure.kind, SkillFailureKind::Internal, "{message}");
            assert_eq!(failure.message, message);
        }
    }

    /// The divergence, through the closure the migration actually uses.
    #[test]
    fn map_scoped_error_routes_unresolved_entity_to_the_refusal() {
        let failure = map_scoped_error(
            VoiceError::UnresolvedEntity {
                kind: "zone",
                name: "snug".to_string(),
                tool: "control_lights_zone_set",
                heard_text: String::new(),
            }
            .into(),
        );
        assert_eq!(failure.kind, SkillFailureKind::UnknownEntity);
        assert_eq!(failure.tool.as_deref(), Some("control_lights_zone_set"));
    }
}
