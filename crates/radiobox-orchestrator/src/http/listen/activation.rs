//! Activation recording + outcome classification for `/listen` turns.
use std::sync::Arc;
use std::time::Instant;

use axum::http::StatusCode;
use serde_json::Value;
use uuid::Uuid;

use crate::server::ServerState;

pub(super) fn intent_via_for_skill(
    via: radiobox_voice::IntentVia,
) -> crate::activations::IntentVia {
    use radiobox_voice::IntentVia as V;
    match via {
        V::Regex => crate::activations::IntentVia::Regex,
        V::Llm => crate::activations::IntentVia::Llm,
        V::None => crate::activations::IntentVia::None,
    }
}

/// Treat refused turns (e.g. maths fallback-template, unsupported-unit) as
/// `Outcome::Refused` for activations even though the HTTP response is 200 OK.
/// A turn is refused when the skill produced a spoken response but no
/// successful command — surfaced via `result.state` in `{fallback_template,
/// unsupported_unit, unsupported_ingredient, evaluation_failed}`. The HTTP
/// status alone can't distinguish refused from success.
pub(super) fn outcome_for_listen(
    status: StatusCode,
    result: &serde_json::Value,
) -> crate::activations::Outcome {
    if status.is_success() {
        match result.get("state").and_then(|v| v.as_str()) {
            Some(
                "fallback_template"
                | "unsupported_unit"
                | "unsupported_ingredient"
                | "evaluation_failed",
            ) => crate::activations::Outcome::Refused,
            _ => crate::activations::Outcome::Success,
        }
    } else {
        crate::activations::Outcome::Error
    }
}

/// Build and submit an activation event. Fire-and-forget. No-op when the
/// writer is disabled or `wav` is `None` (e.g. capture opted out).
///
/// `skill` is the kebab-case id of the dispatching skill (e.g. `"timer"`,
/// `"playback-control"`, `"bbc"`). `None` is only used for pre-router
/// errors like multipart validation failures.
#[allow(clippy::too_many_arguments)]
pub(super) async fn record_listen_activation(
    state: &Arc<ServerState>,
    turn_id: Uuid,
    wav: Option<Vec<u8>>,
    asr: Option<crate::activations::AsrInfo>,
    skill: Option<&'static str>,
    via: crate::activations::IntentVia,
    command: Option<String>,
    args: Option<Value>,
    outcome: crate::activations::Outcome,
    started_at: Instant,
    error: Option<String>,
    route_path: crate::skills::RoutePath,
    picker_pick: Option<String>,
    picker_invalid_response: bool,
    picker_kind: Option<crate::skills::PickerMechanism>,
    wake_confidence: Option<f32>,
) {
    if !state.activation_writer.enabled() {
        return;
    }
    let wav = match wav {
        Some(w) => w,
        None => return,
    };
    let current_provider = state.playback.current_provider().await;
    let event = crate::activations::ActivationEvent {
        turn_id,
        recorded_at: chrono::Utc::now(),
        wake_confidence,
        wav,
        asr,
        intent: crate::activations::IntentInfo {
            skill: skill.unwrap_or("monolithic").to_string(),
            via,
            command,
            args,
        },
        outcome,
        total_ms: started_at.elapsed().as_millis() as u64,
        error,
        route_path,
        picker_pick,
        picker_invalid_response,
        picker_kind,
        current_provider,
    };
    state.activation_writer.record(event);
}
