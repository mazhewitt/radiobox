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
use radiobox_voice::{tools, Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use serde_json::{json, Value};
use tracing::{info, warn};
use uuid::Uuid;

use super::OrchestratorContext;
use crate::confirmation::speak_error;

pub mod colour;
pub mod config;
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

/// Aggregator-path dispatch. Used by `LlmFallthroughSkill::dispatch_resolved`
/// when the LLM picked `control_lights_zone_set` from the union (the
/// ASR-degraded safety net path). The canonical zone name comes from the
/// resolved command; we look it up against the runtime stashed on
/// `ServerState`. When `ServerState.lights_runtime` is `None` (no zones
/// configured on this host), we surface a spoken validation error rather
/// than silently dropping the command.
pub(crate) async fn dispatch_lights_resolved(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let (zone_name, on, description) = match &resolved.playable {
        ResolvedPlayable::ControlLightsZoneSet {
            zone,
            on,
            description,
        } => (zone, *on, description.as_deref()),
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_lights_resolved called with non-lights playable: {other:?}"),
            )
            .with_tool("control_lights_zone_set"));
        }
    };
    let Some(runtime) = ctx.state.lights_runtime.as_ref() else {
        warn!(
            zone = zone_name.as_str(),
            "control_lights_zone_set dispatched on a host with no lights runtime — \
             check that lights.yaml has zones and that the orchestrator restarted"
        );
        return Err(SkillFailure::new(
            SkillFailureKind::Validation,
            "no lighting zones configured on this host",
        )
        .with_tool("control_lights_zone_set"));
    };
    let Some(zone) = runtime.find_by_canonical(zone_name) else {
        let available: Vec<&str> = runtime
            .zones
            .iter()
            .filter_map(|z| z.aliases_lc.first().map(String::as_str))
            .collect();
        warn!(
            zone = zone_name.as_str(),
            available = ?available,
            "control_lights_zone_set named a zone that is not configured"
        );
        return Err(SkillFailure::new(
            SkillFailureKind::UnknownEntity,
            format!(
                "lighting zone `{}` is not configured (configured: {:?})",
                zone_name, available
            ),
        )
        .with_tool("control_lights_zone_set"));
    };
    // A colour/white/scene description resolves deterministically here —
    // the LLM only extracted the slot. An unresolvable description on the
    // aggregator path is a validation error (we already committed to the
    // lights tool), surfaced as a spoken failure upstream.
    if let Some(desc) = description {
        let Some(resolved_light) = colour::resolve(desc) else {
            warn!(
                zone = zone_name.as_str(),
                description = desc,
                "control_lights_zone_set description did not resolve to a colour/white/scene"
            );
            return Err(SkillFailure::new(
                SkillFailureKind::UnknownEntity,
                format!("don't know the colour/scene `{desc}`"),
            )
            .with_tool("control_lights_zone_set"));
        };
        info!(
            zone = zone_name.as_str(),
            description = resolved_light.canonical.as_str(),
            "dispatching lights colour via aggregator path"
        );
        return Ok(dispatch_zone(
            ctx,
            &zone.backend,
            resolved_light.command,
            Some(&resolved_light.canonical),
            via,
        )
        .await);
    }
    info!(
        zone = zone_name.as_str(),
        state = if on { "on" } else { "off" },
        "dispatching lights via aggregator path"
    );
    let cmd = if on {
        LightCommand::On
    } else {
        LightCommand::Off
    };
    Ok(dispatch_zone(ctx, &zone.backend, cmd, None, via).await)
}

/// Issue the zone command and the spoken confirmation concurrently. The
/// device call is NOT gated on Piper readiness — per the spec, the bulb
/// must flip on the zone's latency budget regardless of TTS cold-start
/// jitter.
///
/// `canonical` is the resolved colour/white/scene description for a `Set`
/// command (e.g. `"sea green"`, `"bright warm white"`). It drives the
/// `"Setting the {zone} lights to {description}."` confirmation and the
/// `state` reported in the result. For on/off it is `None`.
pub async fn dispatch_zone(
    ctx: &OrchestratorContext,
    zone: &Arc<dyn LightZone>,
    cmd: LightCommand,
    canonical: Option<&str>,
    via: IntentVia,
) -> SkillOutcome {
    let zone_name = zone.name().to_string();
    // The `state` string reported in the JSON result and the activation
    // args. On/off speak the literal verb; a colour command reports its
    // canonical description.
    let state_word: String = match (&cmd, canonical) {
        (LightCommand::On, _) => "on".to_string(),
        (LightCommand::Off, _) => "off".to_string(),
        (LightCommand::Set(_), Some(desc)) => desc.to_string(),
        (LightCommand::Set(_), None) => "set".to_string(),
    };
    let is_colour = matches!(cmd, LightCommand::Set(_));
    let outcome = zone.set(cmd).await;
    let (success, spoken, partial_count) = match &outcome {
        ZoneOutcome::Ok { partial_failures } => {
            let spoken = if is_colour {
                // Fixed colour-confirmation syntax (spec): canonical zone
                // name + canonical resolved description.
                format!(
                    "Setting the {} lights to {}.",
                    zone_name,
                    canonical.unwrap_or("that")
                )
            } else {
                format!("{} lights {}", zone_name, state_word)
            };
            (true, spoken, partial_failures.len())
        }
        ZoneOutcome::AllFailed { errors } => {
            for e in errors {
                warn!(
                    zone = zone_name.as_str(),
                    device = e.device.as_str(),
                    reason = e.reason.as_str(),
                    "zone command failed for device",
                );
            }
            (false, format!("{} lights aren't responding", zone_name), 0)
        }
        ZoneOutcome::Unsupported => {
            // Colour/scene command on a backend that can't change colour
            // (e.g. a Shelly relay). NO state change happened; speak a
            // polite refusal.
            (
                false,
                format!("the {} lights can't change colour", zone_name),
                0,
            )
        }
    };
    // Both `tokio::spawn` calls below are detached: a panic inside the
    // closure body would NOT surface as an orchestrator error because
    // the `JoinHandle` is dropped. This is acceptable for the lights
    // path because both bodies are simple I/O wrappers (`cancel_ack` →
    // POST to loopback; `speak_error` → POST to Piper) and a panic
    // there would represent a bug in the satellite/Piper clients
    // themselves, which would already be logged at their own seams.
    // Cancel the satellite's deferred speech-ack synchronously BEFORE
    // spawning the Piper call. The device command has already returned;
    // the satellite would otherwise play its short "done" tick at
    // `T_end + RADIOBOX_ACK_GRACE_MS`, then our TTS phrase would land on
    // top. Fire-and-forget (the cancel is a hint, not load-bearing —
    // worst case the two audio clips overlap briefly).
    let cancel_satellite = ctx.state.satellite_client.clone();
    tokio::spawn(async move {
        if let Err(err) = cancel_satellite.cancel_ack().await {
            warn!(
                event = "ack.cancel_failed",
                error = %err,
                "satellite /cancel-ack failed before lights TTS; deferred ack may collide"
            );
        }
    });
    // Fire the Piper call but do NOT await it — the orchestrator's reply
    // returns immediately and the WAV arrives when synthesis completes.
    // Cloning state is cheap (Arc) and avoids holding the dispatch
    // future open on cold-start jitter.
    let state = ctx.state.clone();
    let spoken_for_tts = spoken.clone();
    let zone_for_log = zone_name.clone();
    // wake-speaker-warmup: task-locals don't cross `tokio::spawn`, so capture
    // non-wake eligibility here and re-establish the scope inside the spawn.
    // A WhatsApp/`/say` lights confirmation after idle must warm the amp before
    // the spoken "lights on" (there is no wake to exploit).
    let warmup_eligible = crate::conversation::warmup_eligible();
    tokio::spawn(async move {
        // `speak_error` is the public Piper entry point that skips the
        // canned-WAV short-circuit; we use it for both success and
        // failure to honour the spec ("SHALL NOT be served from the
        // canned-WAV short-circuit pool"). It returns `Option<TtsDiagnostic>`
        // — `None` means TTS is disabled or the synth failed. We log
        // both cases so a silent failure is visible in the journal.
        let speak = speak_error(&state, &spoken_for_tts);
        let diag = if warmup_eligible {
            crate::conversation::with_warmup_eligible(speak).await
        } else {
            speak.await
        };
        match diag {
            Some(diag) if diag.success => {
                info!(
                    zone = zone_for_log.as_str(),
                    text = spoken_for_tts.as_str(),
                    "lights tts spoken"
                );
            }
            Some(diag) => {
                warn!(
                    zone = zone_for_log.as_str(),
                    text = spoken_for_tts.as_str(),
                    error = ?diag.error,
                    "lights tts synth failed"
                );
            }
            None => {
                warn!(
                    zone = zone_for_log.as_str(),
                    text = spoken_for_tts.as_str(),
                    "lights tts disabled or unreachable — no spoken confirmation"
                );
            }
        }
    });

    SkillOutcome {
        via,
        tool: Some("control_lights_zone_set".to_string()),
        result: json!({
            "zone": zone_name,
            "state": state_word,
            "success": success,
            "partial_failures": partial_count,
        }),
        confirmation: None, // spoken above; do not double-speak
        activation_args: json!({
            "zone": zone_name,
            "state": state_word,
        }),
        attributed_skill: Some("control_lights"),
        follow_up: None,
    }
}

#[cfg(test)]
mod tests {
    use super::tests_common::{fixture_zone, lights_ctx, runtime_with, zone_set_cmd};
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

    /// Task 3.1 regression: the aggregator path dispatches a snapped
    /// canonical zone (`living room`, as the LLM would emit after mapping
    /// "sitting room") with a normalised in-vocabulary colour (`yellow`,
    /// the LLM's mapping of "banana"). No new dispatch logic — the existing
    /// `find_by_canonical` + `colour::resolve` produce the command.
    #[tokio::test]
    async fn dispatch_resolved_snapped_zone_and_normalised_colour() {
        let (living, log) = fixture_zone("living room");
        let runtime = runtime_with(vec![
            (vec!["kitchen"], fixture_zone("kitchen").0),
            (vec!["living room", "sitting room"], living),
        ]);
        let ctx = lights_ctx(runtime);

        let outcome = dispatch_lights_resolved(
            &ctx,
            &zone_set_cmd("living room", true, Some("yellow")),
            IntentVia::Llm,
        )
        .await
        .expect("snapped zone + normalised colour dispatches");

        assert_eq!(outcome.result["zone"], "living room");
        assert_eq!(outcome.result["state"], "yellow");
        assert_eq!(outcome.result["success"], true);

        let logged = log.lock().unwrap();
        assert_eq!(logged.len(), 1, "exactly one command issued to the zone");
        match &logged[0] {
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Xy { .. }),
                brightness: Some(50),
                dynamic: false,
            }) => {}
            other => panic!("expected yellow Xy at 50%, got {other:?}"),
        }
    }

    /// Spec "a colour command implies the zone turns on": even when the
    /// resolved command carries `on=false`, a present `description` takes the
    /// colour branch and issues a `Set` (which turns the zone on) — the
    /// `off` signal does not suppress the colour. Guards the mutual-exclusion
    /// note in the schema (`state` XOR `description`) at the dispatch layer.
    #[tokio::test]
    async fn dispatch_resolved_colour_wins_over_off_and_turns_on() {
        let (balcony, log) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony"], balcony)]);
        let ctx = lights_ctx(runtime);

        let outcome = dispatch_lights_resolved(
            &ctx,
            &zone_set_cmd("balcony", false, Some("yellow")),
            IntentVia::Llm,
        )
        .await
        .expect("colour description dispatches even with on=false");

        assert_eq!(
            outcome.result["state"], "yellow",
            "reports the colour, not 'off'"
        );
        assert_eq!(outcome.result["success"], true);
        let logged = log.lock().unwrap();
        assert_eq!(logged.len(), 1);
        assert!(
            matches!(logged[0], LightCommand::Set(_)),
            "issues a Set (turns on), not Off: {:?}",
            logged[0]
        );
    }

    /// Spec scenario "LLM-emitted zone is still validated strictly": a zone
    /// that is not configured surfaces UnknownEntity and issues no command.
    #[tokio::test]
    async fn dispatch_resolved_off_roster_zone_is_rejected() {
        let (kitchen, log) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        let ctx = lights_ctx(runtime);

        let err =
            dispatch_lights_resolved(&ctx, &zone_set_cmd("garage", true, None), IntentVia::Llm)
                .await
                .expect_err("an unconfigured zone must be rejected");
        assert_eq!(err.kind, SkillFailureKind::UnknownEntity);
        assert!(log.lock().unwrap().is_empty(), "no command issued");
    }

    /// An off-vocabulary colour the LLM failed to normalise still degrades
    /// to a clean UnknownEntity rather than a wrong action.
    #[tokio::test]
    async fn dispatch_resolved_off_vocab_colour_is_rejected() {
        let (balcony, log) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony"], balcony)]);
        let ctx = lights_ctx(runtime);

        let err = dispatch_lights_resolved(
            &ctx,
            &zone_set_cmd("balcony", true, Some("banana")),
            IntentVia::Llm,
        )
        .await
        .expect_err("an unresolvable colour must be rejected");
        assert_eq!(err.kind, SkillFailureKind::UnknownEntity);
        assert!(log.lock().unwrap().is_empty(), "no command issued");
    }
}
