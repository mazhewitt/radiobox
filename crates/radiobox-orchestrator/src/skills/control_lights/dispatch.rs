//! Lights dispatch: the aggregator-path entry point
//! ([`dispatch_lights_resolved`]) and the shared zone-command +
//! spoken-confirmation seam ([`dispatch_zone`]) every route funnels into.

use std::sync::Arc;

use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use serde_json::json;
use tracing::{info, warn};

use super::colour;
use super::zone::{LightCommand, LightZone, ZoneOutcome};
use crate::confirmation::speak_error;
use crate::skills::OrchestratorContext;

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
        reply_text: None,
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
