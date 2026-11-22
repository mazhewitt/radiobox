//! `POST /whatsapp/inbound`: webhook receiver for the WhatsApp bridge fork.
//!
//! The bridge POSTs every text message in a chat it's a member of to this
//! endpoint. The handler:
//!
//! 1. Records `inbound_last_seen_at` for `/health` diagnostics.
//! 2. Allowlists by `chat_jid` against `RADIOBOX_CONTROL_GROUP_JID`.
//! 3. Dedupes by `message_id` against an in-memory LRU.
//! 4. Dispatches through the same `SkillRouter` `/say` uses, with
//!    `OrchestratorContext::wa_reply_to` set so the inbound handler can
//!    fan the result back out to WhatsApp.
//! 5. After dispatch, fires the kitchen TTS path (so audio side-effects
//!    mirror voice) AND a ▶️ / ❌ reaction on the originating message,
//!    plus a prose `/api/send` reply if the tool emitted prose.
//!
//! See `openspec/changes/add-whatsapp-control/design.md` D5–D7.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::server::{now_rfc3339, ServerState};
use crate::skills::{OrchestratorContext, WaReplyTarget};

/// Fixed-capacity LRU of recently-seen WhatsApp `message_id`s. In-process,
/// non-persistent. Restarts wipe it — see design.md D4 for the trade-off.
#[derive(Debug)]
pub struct DedupLru {
    cap: usize,
    seen: VecDeque<String>,
    set: HashSet<String>,
}

impl DedupLru {
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            cap,
            seen: VecDeque::with_capacity(cap),
            set: HashSet::with_capacity(cap),
        }
    }

    /// Returns `true` if `id` was newly inserted (i.e. not seen before),
    /// `false` if it was already present in the LRU.
    pub fn check_and_insert(&mut self, id: &str) -> bool {
        if self.set.contains(id) {
            return false;
        }
        if self.seen.len() >= self.cap {
            if let Some(evicted) = self.seen.pop_front() {
                self.set.remove(&evicted);
            }
        }
        self.seen.push_back(id.to_string());
        self.set.insert(id.to_string());
        true
    }

    #[cfg(test)]
    pub fn capacity(&self) -> usize {
        self.cap
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.seen.len()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct InboundPayload {
    pub chat_jid: String,
    #[serde(default)]
    pub sender_jid: String,
    pub message_id: String,
    pub text: String,
    #[serde(default)]
    pub timestamp: String,
}

/// axum handler for `POST /whatsapp/inbound`.
pub async fn post_whatsapp_inbound(
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<InboundPayload>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let payload = match payload {
        Ok(p) => p.0,
        Err(err) => {
            // 4xx so the bridge does not retry (per design.md D7).
            tracing::warn!(
                kind = "whatsapp_inbound_dropped",
                reason = "malformed_payload",
                error = %err.body_text(),
                "WA inbound rejected: malformed JSON payload"
            );
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "reason": "malformed_payload",
                    "error": err.body_text(),
                })),
            )
                .into_response();
        }
    };

    // Update `/health` diagnostic regardless of allowlist / dedup outcome.
    *state.inbound_last_seen_at.write().await = Some(now_rfc3339());

    // Allowlist: missing config → drop.
    let allowed = state.config.control_group_jid.clone();
    if allowed.is_empty() {
        tracing::debug!(
            kind = "whatsapp_inbound_dropped",
            reason = "control_jid_unset",
            chat_jid = %payload.chat_jid,
            message_id = %payload.message_id,
            "WA inbound dropped: RADIOBOX_CONTROL_GROUP_JID not configured"
        );
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "dispatched": false,
                "reason": "control_jid_unset",
            })),
        )
            .into_response();
    }

    // Allowlist: chat_jid mismatch → drop.
    if payload.chat_jid != allowed {
        tracing::debug!(
            kind = "whatsapp_inbound_dropped",
            reason = "chat_jid_mismatch",
            chat_jid = %payload.chat_jid,
            message_id = %payload.message_id,
            "WA inbound dropped: chat_jid does not match RADIOBOX_CONTROL_GROUP_JID"
        );
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "dispatched": false,
                "reason": "chat_jid_mismatch",
            })),
        )
            .into_response();
    }

    // Dedup: hit → drop (no dispatch, no react). Insert on miss.
    let is_new = {
        let mut lru = state.whatsapp_inbound_lru.lock().await;
        lru.check_and_insert(&payload.message_id)
    };
    if !is_new {
        tracing::debug!(
            kind = "whatsapp_inbound_dropped",
            reason = "dedup_hit",
            message_id = %payload.message_id,
            "WA inbound dropped: message_id already seen"
        );
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "dispatched": false,
                "reason": "dedup_hit",
            })),
        )
            .into_response();
    }

    tracing::info!(
        chat_jid = %payload.chat_jid,
        sender_jid = %payload.sender_jid,
        message_id = %payload.message_id,
        text = %payload.text,
        "WA inbound accepted; dispatching in background"
    );

    // Ack the bridge IMMEDIATELY (200 OK) so its 5s webhook deadline never
    // races against slow skill dispatch (BBC resolver call, LLM aggregator,
    // Spotify auth, etc.). The actual skill routing + WA fan-out runs in
    // a detached tokio task; failures are logged but cannot be propagated
    // back to the bridge — and shouldn't be, because the bridge's only job
    // here is "did you receive the message?" not "did dispatch succeed?".
    //
    // The bridge sends no `X-Radiobox-Turn`, so mint one turn_id per accepted
    // message and open the task-local turn scope INSIDE the spawned future
    // (task-locals do not cross `tokio::spawn`). Every span of the dispatch
    // then shares it, tagged `turn_id_origin = "self"` per latency-observability.
    let state_for_task = state.clone();
    let turn_id = uuid::Uuid::new_v4();
    tokio::spawn(radiobox_common::span::run_with_turn_id(
        turn_id,
        async move {
            let mut recv_span =
                radiobox_common::span::SpanGuard::start("orchestrator", "orch.recv", turn_id);
            recv_span.set_attr("turn_id_origin", "self");
            recv_span.set_attr("source", "whatsapp");
            match dispatch_and_fanout(state_for_task, payload).await {
                Ok(()) => recv_span.end(true),
                Err(kind) => {
                    recv_span.set_attr("outcome", kind);
                    recv_span.end(false);
                }
            }
        },
    ));

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "accepted": true,
        })),
    )
        .into_response()
}

/// Run the skill router for an allowlisted, deduped inbound and fan the
/// result out to WhatsApp (▶️/❌ react + optional prose reply) and to the
/// kitchen (TTS path mirrors voice). Detached from the HTTP request: the
/// bridge has already been acked with 200 OK before this runs.
///
/// Returns `Err(kind)` with the `AppError` wire kind when the skill router
/// failed (the ❌ path) so the caller can stamp `orch.recv.outcome`, as /say does.
async fn dispatch_and_fanout(
    state: Arc<ServerState>,
    payload: InboundPayload,
) -> Result<(), &'static str> {
    let utterance = radiobox_voice::Utterance::text(payload.text.clone());
    let target = WaReplyTarget {
        chat_jid: payload.chat_jid.clone(),
        message_id: payload.message_id.clone(),
    };
    // Captured here because the bridge's `/api/react` needs the original
    // sender JID for whatsmeow's BuildReaction; the `WaReplyTarget` itself
    // intentionally stays narrow (chat + message id only).
    let original_sender_jid = payload.sender_jid.clone();
    let ctx = OrchestratorContext::with_wa_reply_to(state.clone(), target.clone());

    // Mirror the voice path's audio side-effects + result-presentation
    // shape. On Ok: run TTS fallback (kitchen speaker) + send prose reply
    // if the result carries one. On Err: speak the error in the kitchen
    // (same call the `/say` error path uses) and we'll stamp ❌ next.
    //
    // wake-speaker-warmup: a WhatsApp turn has no wake word, so the satellite
    // never warmed the amp. Mark the whole route+speak scope eligible for a
    // Piper lead-in — skills that speak from within the router inherit it via
    // the `warmup_eligible` task-local.
    //
    // wake-warmup-boop-race/04: also nudge the A10's line-in gate (detached,
    // best-effort) — in a deaf spell the lead-in alone won't open it.
    let _ = crate::a10_gate::spawn_a10_gate_nudge(&state.eq_config);
    let dispatch_result = crate::conversation::with_warmup_eligible(async {
        let route_result = state.skill_router.route(&ctx, utterance).await;
        match route_result.result {
            Ok(outcome) => {
                // WhatsApp text input has no preceding /listening/start, so
                // end_listen is a no-op for the once-per-window guard. The
                // call is here for symmetry with /say and /listen so that
                // resume policy stays in one place.
                state.conversation.end_listen_tts_only(&state, None).await;
                // Mirror the voice/say path: speak the skill's structured
                // confirmation in the kitchen (canned-WAV-first, Piper fallback)
                // and fan the same text out to WhatsApp as a prose reply. Skills
                // that speak themselves (e.g. shopping-list) return
                // `confirmation: None` and stay silent here — no double-speak.
                // Self-speaking skills whose reply IS the answer (now-playing,
                // weather) carry it in `reply_text`: WhatsApp gets the text,
                // the kitchen is not dispatched again.
                let reply = match (&outcome.confirmation, &outcome.reply_text) {
                    (Some(confirmation), _) => {
                        let _ = crate::confirmation::dispatch_confirmation_hinted(
                            &state,
                            confirmation,
                        )
                        .await;
                        Some(confirmation.text.as_str())
                    }
                    (None, Some(text)) => Some(text.as_str()),
                    (None, None) => None,
                };
                if let Some(text) = reply {
                    if let Err(err) = state.whatsapp_client.send(&target.chat_jid, text).await {
                        tracing::warn!(
                            kind = "whatsapp_send_failed",
                            chat_jid = %target.chat_jid,
                            message_id = %target.message_id,
                            error = ?err,
                            "WA prose reply failed; kitchen TTS already spoke"
                        );
                    }
                }
                Ok(())
            }
            Err(failure) => {
                // Speak the kitchen error (mirror voice). The /say path runs
                // the same call to render the error and speak it; we discard
                // the Response and only keep the speak side effect.
                let should_speak = failure.speak_error_on_failure;
                let (confirmation_tts, existing_error_tts) =
                    crate::http::take_skill_failure_tts_diagnostics(&failure);
                let app_error = crate::http::skill_failure_to_app_error(failure);
                let kind = app_error.kind();
                let _ = crate::http::voice_error_response_with_policy(
                    &state,
                    app_error,
                    confirmation_tts,
                    existing_error_tts,
                    should_speak,
                )
                .await;
                Err(kind)
            }
        }
    })
    .await;
    let dispatch_ok = dispatch_result.is_ok();

    let emoji = if dispatch_ok {
        "\u{25b6}\u{fe0f}"
    } else {
        "\u{274c}"
    };
    if let Err(err) = state
        .whatsapp_client
        .react(
            &target.message_id,
            &target.chat_jid,
            &original_sender_jid,
            emoji,
        )
        .await
    {
        tracing::warn!(
            kind = "whatsapp_react_failed",
            chat_jid = %target.chat_jid,
            message_id = %target.message_id,
            error = ?err,
            "failed to send WhatsApp reaction; dispatch outcome unchanged"
        );
    }

    tracing::info!(
        chat_jid = %target.chat_jid,
        message_id = %target.message_id,
        dispatched = dispatch_ok,
        "WA inbound fan-out complete"
    );
    dispatch_result
}

#[cfg(test)]
#[path = "whatsapp_inbound_tests.rs"]
mod tests;
