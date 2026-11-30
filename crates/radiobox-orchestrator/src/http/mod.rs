use std::sync::Arc;

use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_common::TURN_ID_HEADER;
use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::server::ServerState;
use crate::tts::TtsDiagnostic;

mod errors;
mod listen;
mod listening;
mod playback;
mod say;
mod shopping;
mod status;
mod tools;
mod warmup;

pub use errors::{
    app_error_to_skill_failure, map_resolve_error, map_resolver_error,
    map_resolver_error_for_skill, skill_failure_to_app_error, spoken_error_message,
    take_skill_failure_tts_diagnostics, voice_error_response_with_policy, AppError,
};
pub use listening::{attempt_implicit_unpause, resume_paused_sources};
pub use playback::{execute_playback_control, record_bbc_play, record_last_bbc};
pub use shopping::{execute_add_to_shopping_list, send_shopping_item_unconfirmed};
pub use tools::handled_tool_names;

pub fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/health", get(status::get_health))
        .route("/mcp/tools", get(status::get_tool_schemas))
        .route("/mcp/tools/now_playing", get(status::get_now_playing))
        .route("/mcp/tools/:tool", post(tools::post_tool))
        .route("/listening/start", post(listening::post_listening_start))
        .route("/listening/cancel", post(listening::post_listening_cancel))
        .route("/spotify/event", post(listening::post_spotify_event))
        .route("/listen", post(listen::post_listen))
        .route("/say", post(say::post_say))
        .route("/voice/warmup", post(warmup::post_voice_warmup))
        .route(
            "/whatsapp/inbound",
            post(crate::whatsapp_inbound::post_whatsapp_inbound),
        )
        .with_state(state)
}

#[derive(Debug, Serialize)]
pub(super) struct Envelope<T>
where
    T: Serialize,
{
    pub(super) ok: bool,
    pub(super) tool: Option<String>,
    pub(super) result: Option<T>,
    pub(super) error: Option<ErrorBody>,
}

#[derive(Debug, Serialize)]
pub(super) struct ErrorBody {
    pub(super) kind: String,
    pub(super) message: String,
}

pub(super) fn ok<T>(tool: Option<&str>, result: T) -> Json<Envelope<T>>
where
    T: Serialize,
{
    Json(Envelope {
        ok: true,
        tool: tool.map(ToString::to_string),
        result: Some(result),
        error: None,
    })
}

/// A graceful non-event: the turn produced no actionable command (e.g. an
/// empty/unintelligible transcript where the model replied with prose).
/// It is NOT an orchestrator fault, so the response is HTTP 200 with
/// `ok:false` and no `error` body — the satellite (which treats any
/// `status >= 400` as a dispatch failure) does not log it as one, and
/// error dashboards do not count user silence as `internal`.
pub(super) fn refused<T>(result: T) -> Json<Envelope<T>>
where
    T: Serialize,
{
    Json(Envelope {
        ok: false,
        tool: None,
        result: Some(result),
        error: None,
    })
}

/// Extract turn_id from `X-Radiobox-Turn` header, or generate a new one.
/// Returns `(turn_id, "inherited")` or `(new_uuid, "self")`.
pub(crate) fn extract_turn_id(headers: &HeaderMap) -> (Uuid, &'static str) {
    if let Some(val) = headers.get(TURN_ID_HEADER) {
        if let Ok(s) = val.to_str() {
            if let Ok(id) = s.parse::<Uuid>() {
                return (id, "inherited");
            }
        }
    }
    (Uuid::new_v4(), "self")
}

/// Signal the satellite to re-arm a no-wake follow-up capture for this
/// turn. Mirrors [`attach_tts_diagnostic`]'s "inject into the result
/// object" pattern. The contract carried to the satellite is a *duration*
/// (`followup_window_ms`), not an absolute deadline: the orchestrator and
/// satellite keep independent monotonic clocks, so the satellite localizes
/// the deadline as `monotonic_now() + followup_window_ms` on receipt. The
/// orchestrator keeps its own `Instant` deadline on the `Conversation` for
/// server-side expiry checks.
pub(super) fn attach_follow_up_signal(result: &mut Value, window_ms: u64) {
    // Flatten the two fields to the top level so the satellite can read
    // `result.expecting_followup` / `result.followup_window_ms` directly.
    if !result.is_object() {
        let value = std::mem::take(result);
        *result = json!({ "value": value });
    }
    if let Value::Object(map) = result {
        map.insert("expecting_followup".to_string(), json!(true));
        map.insert("followup_window_ms".to_string(), json!(window_ms));
    }
}

/// Signal the satellite to open its after-boop capture window for THIS
/// turn: the orchestrator has played the late-boop and the turn produced
/// nothing to act on, so the boop's "go ahead, I'm listening" promise has
/// to be honoured by a real window (`.scratch/archive/boop-then-nothing-listens/01`).
///
/// Unlike [`attach_follow_up_signal`] this carries no duration — the
/// satellite already owns the after-boop window's patience (it runs the
/// same window a no-speech window 1 would have run), and keeping the knob
/// in one place means tuning it tunes both paths. An orchestrator that
/// re-prompts holds the listen window open instead of completing it; the
/// satellite ends it by dispatching, or by `/listening/cancel` when the
/// window times out, with the listen-watchdog as the backstop.
pub(super) fn attach_reprompt_signal(result: &mut Value) {
    if !result.is_object() {
        let value = std::mem::take(result);
        *result = json!({ "value": value });
    }
    if let Value::Object(map) = result {
        map.insert("expecting_reprompt".to_string(), json!(true));
    }
}

pub(super) fn attach_tts_diagnostic(result: &mut Value, tts: Option<TtsDiagnostic>) {
    let Some(tts) = tts else {
        return;
    };
    let diagnostic = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
    match result {
        Value::Object(map) => {
            map.insert("tts".to_string(), diagnostic);
        }
        _ => {
            let value = std::mem::take(result);
            *result = json!({
                "value": value,
                "tts": diagnostic,
            });
        }
    }
}
