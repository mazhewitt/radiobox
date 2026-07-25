//! `ControlLightsSkill` — regex-claimed on/off control for configured
//! lighting zones (Shelly Gen1 relays, Hue Bridge grouped_light).
//!
//! Routing:
//! - `claims_via_regex: true` — three-condition AND (lights/lamp token +
//!   on/off token + a configured zone alias). Built dynamically from
//!   the zone set so adding a zone in YAML is enough.
//! - `picker_advertised: true` — degraded-ASR turns that drop the
//!   `lights` token still reach the skill via the picker overlay.
//! - `aggregator_order: Some(10)` — exposed as a `control_lights_zone_set`
//!   tool on the aggregator union so the LLM path can dispatch the skill
//!   when neither regex nor picker fires.
//!
//! Spoken confirmation goes through live Piper (NOT the canned-WAV
//! short-circuit) — the `{zone × state}` set will grow with future
//! zones and the bake step would scale poorly.

use std::sync::Arc;

use async_trait::async_trait;
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{tools, Input, ResolvedPlayable, VoiceConfig};
use serde_json::Value;
use uuid::Uuid;

use super::OrchestratorContext;

pub mod colour;
pub mod config;
pub mod dispatch;
#[cfg(test)]
mod dispatch_tests;
pub mod hue;
pub mod init;
#[cfg(test)]
mod init_tests;
pub mod intent;
pub mod runtime;
pub mod shelly;
#[cfg(test)]
mod tests_common;
pub mod zone;

use dispatch::{dispatch_lights_resolved, dispatch_zone};
use intent::{match_intent, MatchedIntent};
use runtime::LightsRuntime;

pub use config::{BackendConfig, LightsConfig, ZoneConfig};
pub use hue::{HueAppKey, HueGroupsCache, HueZone};
pub use shelly::{ShellyDevice, ShellyZone};
pub use zone::{ColorTarget, DeviceError, LightCommand, LightState, LightZone, ZoneOutcome};

pub struct ControlLightsSkill {
    runtime: Arc<LightsRuntime>,
}

impl ControlLightsSkill {
    pub fn new(runtime: Arc<LightsRuntime>) -> Self {
        Self { runtime }
    }

    /// Scoped LLM dispatch for the picker-overlay near-miss path. Sends the
    /// live `control_lights_zone_set` schema (configured zones + colour
    /// vocabulary) and the snap/normalise prompt to gemma, then resolves
    /// and dispatches through [`dispatch_lights_resolved`]. An off-roster
    /// zone or off-vocabulary colour degrades to that path's strict
    /// UnknownEntity refusal — never a wrong action.
    async fn dispatch_scoped(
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
/// vs internal). Mirrors the per-skill helper in `bbc.rs` / `weather.rs`.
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

static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: true,
    aggregator_order: Some(10),
    // Lights must claim before BBC and Spotify so a hypothetical
    // collision (e.g. "play the kitchen lights playlist") doesn't get
    // stolen by a music-keyword regex. NowPlaying, PlaybackControl,
    // StopEverything stay first because they operate on the active
    // playback session, not a lighting zone.
    //
    // **Hard dependency**: if either `bbc` or `spotify` is ever removed
    // from the production registry while this skill is still
    // registered, `SkillRegistry::build` will panic at boot
    // ("no skill with that id is registered" — see
    // `registry.rs:unknown_before_reference_panics` test). Update this
    // `before:` list in the same change that drops the referent skill.
    before: &["bbc", "spotify"],
};

#[async_trait]
impl Skill<OrchestratorContext> for ControlLightsSkill {
    fn id(&self) -> &'static str {
        "control_lights"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "control configured lighting zones (kitchen, balcony): on/off, plus colour / white tone / scene on colour-capable (Hue) zones"
    }

    /// Claim-only skill: `try_dispatch` returns `None` so the registry's
    /// claim phase is the sole entry point. The default `dispatch` impl
    /// will never run because `claim` returns `Some` with a stashed state.
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        let _matched = match_intent(&self.runtime, &utt.text)?;
        Some(Claim::empty().with_diagnostic("lights-regex"))
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        // Fast path: the regex `match_intent` resolves exact phrasings
        // (configured alias + on/off or an in-table colour) with no LLM.
        // This is always the case on the regex-claim route (`claim` ran
        // `match_intent` first) and on the picker route when the picked
        // utterance happens to be exact.
        if let Some(matched) = match_intent(&self.runtime, &utt.text) {
            let zone = matched.zone();
            return match matched {
                MatchedIntent::OnOff { on, .. } => {
                    let cmd = if on {
                        LightCommand::On
                    } else {
                        LightCommand::Off
                    };
                    Ok(dispatch_zone(ctx, &zone.backend, cmd, None, IntentVia::Regex).await)
                }
                MatchedIntent::Colour { resolved, .. } => Ok(dispatch_zone(
                    ctx,
                    &zone.backend,
                    resolved.command,
                    Some(&resolved.canonical),
                    IntentVia::Regex,
                )
                .await),
            };
        }
        // Near-miss path: the picker routed this utterance here but the
        // regex couldn't resolve it (a room synonym not in the alias list,
        // or a colour word not in the table). Run the scoped LLM call so
        // gemma snaps the zone / normalises the colour into the live tool
        // schema, then dispatch through the shared resolved path (which
        // keeps `find_by_canonical` / `colour::resolve` strict). Mirrors
        // the BBC / weather scoped-dispatch pattern.
        self.dispatch_scoped(ctx, utt).await
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(radiobox_common::skill_prompts::CONTROL_LIGHTS_PROMPT_FRAGMENT)
    }

    /// Build the `control_lights_zone_set` schema from the live runtime so
    /// the LLM sees this install's actual configured zones and the
    /// orchestrator's resolvable colour vocabulary. Near-miss room names
    /// snap to the closest of these zones; near-miss colours normalise to
    /// the closest vocabulary entry — both validated downstream by
    /// `find_by_canonical` / `colour::resolve` (which stay strict).
    fn tool_subset(&self) -> Vec<Value> {
        let zones: Vec<String> = self
            .runtime
            .zones
            .iter()
            .map(|z| z.backend.name().to_string())
            .collect();
        vec![
            radiobox_common::skill_prompts::control_lights_zone_set_schema(
                &zones,
                &colour::known_vocabulary(),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::tests_common::{fixture_zone, runtime_with};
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

    /// Drift guard: the colour vocabulary mirrored in `radiobox-common`
    /// (for the static `default_intent_*` path, which can't reach
    /// `colour.rs`) must equal the live table-derived vocabulary. If a
    /// colour is added to / removed from `colour.rs` without updating the
    /// common const (or vice versa), this fails before the eval gate.
    #[test]
    fn common_colour_vocab_matches_table_derived_vocab() {
        use std::collections::BTreeSet;
        let live: BTreeSet<&str> = colour::known_vocabulary().into_iter().collect();
        let mirror: BTreeSet<&str> = radiobox_common::skill_prompts::CONTROL_LIGHTS_COLOUR_VOCAB
            .iter()
            .copied()
            .collect();
        assert_eq!(
            live, mirror,
            "colour vocabulary drift between colour::known_vocabulary() and \
             radiobox_common CONTROL_LIGHTS_COLOUR_VOCAB"
        );
    }

    /// Task 2.5: the orchestrator-path schema (built from the live runtime)
    /// presents the configured zone roster, and its colour vocabulary is
    /// non-empty and covers every name `colour::known_vocabulary()` returns.
    #[test]
    fn tool_subset_schema_reflects_runtime_zones_and_vocab() {
        let (kitchen, _) = fixture_zone("kitchen");
        let (balcony, _) = fixture_zone("balcony");
        let (living, _) = fixture_zone("living room");
        let runtime = runtime_with(vec![
            (vec!["kitchen"], kitchen),
            (vec!["balcony", "outside"], balcony),
            (vec!["living room", "sitting room"], living),
        ]);
        let skill = ControlLightsSkill::new(Arc::new(runtime));
        let tools = skill.tool_subset();
        assert_eq!(tools.len(), 1, "exactly one control_lights tool");
        let props = &tools[0]["function"]["parameters"]["properties"];

        let zone_desc = props["zone"]["description"]
            .as_str()
            .expect("zone description is a string");
        for zone in ["kitchen", "balcony", "living room"] {
            assert!(
                zone_desc.contains(zone),
                "zone description must enumerate configured zone {zone:?}: {zone_desc}"
            );
        }

        let colour_desc = props["description"]["description"]
            .as_str()
            .expect("description param is a string");
        let vocab = colour::known_vocabulary();
        assert!(!vocab.is_empty(), "vocabulary is non-empty");
        for name in &vocab {
            assert!(
                colour_desc.contains(name),
                "colour vocabulary entry {name:?} missing from schema description: {colour_desc}"
            );
        }
    }
}
