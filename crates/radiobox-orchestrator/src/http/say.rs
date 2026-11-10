use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use radiobox_common::span::{run_with_turn_id, SpanGuard};

use crate::confirmation::dispatch_confirmation_hinted;
use crate::server::ServerState;

use super::errors::{
    skill_failure_to_app_error, take_skill_failure_tts_diagnostics, voice_error_response,
    voice_error_response_with_policy, AppError,
};
use super::{attach_tts_diagnostic, extract_turn_id, ok};

#[derive(serde::Deserialize)]
pub(super) struct SayRequest {
    text: String,
}

pub(super) async fn post_say(
    headers: HeaderMap,
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<SayRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (turn_id, origin) = extract_turn_id(&headers);
    run_with_turn_id(turn_id, async move {
        let mut recv_span = SpanGuard::start("orchestrator", "orch.recv", turn_id);
        if origin == "self" {
            recv_span.set_attr("turn_id_origin", "self");
        }
        let request = match payload {
            Ok(payload) => payload.0,
            Err(err) => {
                recv_span.set_attr("ok", false);
                recv_span.end(false);
                let error = AppError::validation(None, err.body_text());
                return voice_error_response(&state, error, None, None).await;
            }
        };

        // wake-warmup-boop-race/04: /say is unprompted speech — nudge the
        // A10's line-in gate now, detached, so it opens in parallel with
        // routing. Best-effort; never awaited. The piper lead-in stays.
        let _ = crate::a10_gate::spawn_a10_gate_nudge(&state.eq_config);
        let utterance = radiobox_voice::Utterance::text(request.text);
        let ctx = crate::skills::OrchestratorContext::with_channel(
            state.clone(),
            crate::skills::Channel::Say,
        );
        let route_result = state.skill_router.route(&ctx, utterance).await;
        let crate::skills::RouteResult {
            skill_id,
            result,
            // route_path/picker_pick are not surfaced through /say's
            // activation record (this endpoint has no activations row),
            // but we destructure the struct so future additions don't
            // silently bypass the diagnostics here.
            route_path: _,
            picker_pick: _,
            picker_invalid_response: _,
            picker_kind: _,
        } = route_result;

        match result {
            Ok(outcome) => {
                recv_span.set_attr("skill", skill_id.to_string());
                recv_span.set_attr("via", outcome.via.as_str().to_string());
                // End-of-listen is state-aware. /say has no
                // /listening/start counterpart in the common path, so
                // this collapses to a no-op via the once-per-window
                // guard. If a watchdog-eligible window IS active (e.g.
                // a /say racing a leaked listen window), end_listen
                // ends it correctly: UserStopped survives, ListenDucked
                // resumes. Resume policy lives here — not in skills.
                state.conversation.end_listen_tts_only(&state, None).await;
                let mut result_value = outcome.result;
                if let Some(confirmation) = outcome.confirmation {
                    // wake-speaker-warmup: `/say` is a non-wake spoken path —
                    // request a Piper lead-in when the gate is likely closed.
                    let tts = crate::conversation::with_warmup_eligible(
                        dispatch_confirmation_hinted(&state, &confirmation),
                    )
                    .await;
                    attach_tts_diagnostic(&mut result_value, tts);
                }
                let response = ok(outcome.tool.as_deref(), result_value).into_response();
                recv_span.end(true);
                response
            }
            Err(failure) => {
                let should_speak = failure.speak_error_on_failure;
                let (confirmation_tts, existing_error_tts) =
                    take_skill_failure_tts_diagnostics(&failure);
                let app_error = skill_failure_to_app_error(failure);
                recv_span.set_attr("outcome", app_error.kind().to_string());
                recv_span.end(false);
                voice_error_response_with_policy(
                    &state,
                    app_error,
                    confirmation_tts,
                    existing_error_tts,
                    should_speak,
                )
                .await
            }
        }
    })
    .await
}
