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
    let state_for_task = state.clone();
    tokio::spawn(async move {
        dispatch_and_fanout(state_for_task, payload).await;
    });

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
async fn dispatch_and_fanout(state: Arc<ServerState>, payload: InboundPayload) {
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
    let dispatch_ok = crate::conversation::with_warmup_eligible(async {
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
                if let Some(confirmation) = &outcome.confirmation {
                    let _ = crate::confirmation::dispatch_confirmation_hinted(&state, confirmation)
                        .await;
                    if let Err(err) = state
                        .whatsapp_client
                        .send(&target.chat_jid, &confirmation.text)
                        .await
                    {
                        tracing::warn!(
                            kind = "whatsapp_send_failed",
                            chat_jid = %target.chat_jid,
                            message_id = %target.message_id,
                            error = ?err,
                            "WA prose reply failed; kitchen TTS already spoke"
                        );
                    }
                }
                true
            }
            Err(failure) => {
                // Speak the kitchen error (mirror voice). The /say path runs
                // the same call to render the error and speak it; we discard
                // the Response and only keep the speak side effect.
                let should_speak = failure.speak_error_on_failure;
                let (confirmation_tts, existing_error_tts) =
                    crate::http::take_skill_failure_tts_diagnostics(&failure);
                let app_error = crate::http::skill_failure_to_app_error(failure);
                let _ = crate::http::voice_error_response_with_policy(
                    &state,
                    app_error,
                    confirmation_tts,
                    existing_error_tts,
                    should_speak,
                )
                .await;
                false
            }
        }
    })
    .await;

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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;
    use axum::extract::State;
    use axum::Json;
    use axum::{routing::post, Router};
    use serde_json::Value;
    use std::sync::{Arc, Mutex as StdMutex};

    fn test_config(
        bridge_url: String,
        control_group_jid: &str,
        whatsapp_inbound_lru_size: usize,
    ) -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: true,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: bridge_url,
            shopping_list_group_jid: String::new(),
            control_group_jid: control_group_jid.to_string(),
            whatsapp_inbound_lru_size,
            timer_state_path: std::env::temp_dir()
                .join(format!("radiobox-wa-test-{}.json", uuid::Uuid::new_v4())),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir()
                .join(format!("radiobox-wa-test-act-{}", uuid::Uuid::new_v4())),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: String::new(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-wa-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-test-spotify-token.json"),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
        }
    }

    #[derive(Default, Clone)]
    struct BridgeCalls {
        react: Arc<StdMutex<Vec<Value>>>,
        send: Arc<StdMutex<Vec<Value>>>,
    }

    async fn spawn_bridge_stub() -> (String, tokio::task::JoinHandle<()>, BridgeCalls) {
        let calls = BridgeCalls::default();
        let react_calls = calls.react.clone();
        let send_calls = calls.send.clone();
        let app = Router::new()
            .route(
                "/api/react",
                post(move |Json(body): Json<Value>| {
                    let calls = react_calls.clone();
                    async move {
                        calls.lock().unwrap().push(body);
                        Json(serde_json::json!({ "success": true, "message": "ok" }))
                    }
                }),
            )
            .route(
                "/api/send",
                post(move |Json(body): Json<Value>| {
                    let calls = send_calls.clone();
                    async move {
                        calls.lock().unwrap().push(body);
                        Json(serde_json::json!({ "success": true, "message": "ok" }))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), task, calls)
    }

    /// Build a `ServerState` wired to the given stub bridge. `text`-based
    /// dispatch will still reach the real skill router, but `dry_run=true`
    /// short-circuits any resolver / Tier 2 work for regex-claimed skills.
    async fn make_test_state(
        bridge_url: String,
        control_group_jid: &str,
        lru: usize,
    ) -> Arc<ServerState> {
        ServerState::new(test_config(bridge_url, control_group_jid, lru)).expect("ServerState")
    }

    fn payload(chat_jid: &str, message_id: &str, text: &str) -> InboundPayload {
        InboundPayload {
            chat_jid: chat_jid.to_string(),
            sender_jid: "alice@s.whatsapp.net".to_string(),
            message_id: message_id.to_string(),
            text: text.to_string(),
            timestamp: "2026-05-17T14:23:11Z".to_string(),
        }
    }

    async fn call_handler(
        state: Arc<ServerState>,
        payload: InboundPayload,
    ) -> axum::response::Response {
        post_whatsapp_inbound(State(state), Ok(Json(payload))).await
    }

    /// Poll a stub-bridge call counter (react or send) until it reaches
    /// `expected` or the timeout expires. The handler now spawns the
    /// dispatch + fan-out, so HTTP return is decoupled from side-effects.
    async fn wait_for_count(
        target: &Arc<StdMutex<Vec<Value>>>,
        expected: usize,
        within: std::time::Duration,
    ) {
        let deadline = std::time::Instant::now() + within;
        loop {
            if target.lock().unwrap().len() >= expected {
                return;
            }
            if std::time::Instant::now() >= deadline {
                let observed = target.lock().unwrap().len();
                panic!("expected count to reach {expected} within {within:?}, observed {observed}");
            }
            tokio::task::yield_now().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    /// Briefly poll asserting that a counter STAYS at or below `max`.
    /// Used to verify a drop path does NOT subsequently dispatch.
    async fn assert_count_stays_at(
        target: &Arc<StdMutex<Vec<Value>>>,
        max: usize,
        within: std::time::Duration,
    ) {
        let deadline = std::time::Instant::now() + within;
        while std::time::Instant::now() < deadline {
            let n = target.lock().unwrap().len();
            assert!(n <= max, "count {n} exceeded max {max}");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    // Dispatch happens in a tokio::spawn now — see `dispatch_and_fanout`.
    // Most tests await stub-bridge counter polls instead of asserting
    // synchronously on the call_handler return.
    const POLL_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);
    const QUIESCE_BUDGET: std::time::Duration = std::time::Duration::from_millis(150);

    #[tokio::test]
    async fn drops_when_chat_jid_does_not_match_allowlist() {
        let (bridge_url, _task, calls) = spawn_bridge_stub().await;
        let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

        let resp = call_handler(state.clone(), payload("other@g.us", "M1", "stop")).await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        // No background dispatch should have spawned; verify the stub
        // never receives a react or send within the quiesce window.
        assert_count_stays_at(&calls.react, 0, QUIESCE_BUDGET).await;
        assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
        // last_seen_at was updated regardless.
        assert!(state.inbound_last_seen_at.read().await.is_some());
    }

    #[tokio::test]
    async fn drops_when_control_group_jid_is_empty() {
        let (bridge_url, _task, calls) = spawn_bridge_stub().await;
        let state = make_test_state(bridge_url, "", 256).await;

        let resp = call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert_count_stays_at(&calls.react, 0, QUIESCE_BUDGET).await;
        assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
        // Spec D10: last-seen-at updates on every receipt (dispatched OR dropped).
        assert!(state.inbound_last_seen_at.read().await.is_some());
    }

    #[tokio::test]
    async fn dedup_blocks_duplicate_message_id() {
        let (bridge_url, _task, calls) = spawn_bridge_stub().await;
        let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

        // First send: dispatches, reacts once (eventually).
        let resp1 = call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
        assert_eq!(resp1.status(), axum::http::StatusCode::OK);
        wait_for_count(&calls.react, 1, POLL_BUDGET).await;

        // Second send with same message_id: dedup hit, no second react.
        let resp2 = call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
        assert_eq!(resp2.status(), axum::http::StatusCode::OK);
        assert_count_stays_at(&calls.react, 1, QUIESCE_BUDGET).await;
    }

    #[tokio::test]
    async fn lru_size_respects_config() {
        let (bridge_url, _task, calls) = spawn_bridge_stub().await;
        // cap = 2 → after inserting 3 distinct IDs, the first one is
        // evicted and a re-send dispatches again.
        let state = make_test_state(bridge_url, "allowed@g.us", 2).await;

        call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
        call_handler(state.clone(), payload("allowed@g.us", "M2", "stop")).await;
        call_handler(state.clone(), payload("allowed@g.us", "M3", "stop")).await;
        wait_for_count(&calls.react, 3, POLL_BUDGET).await;

        // M1 is the oldest; cap=2 means inserting M3 evicted it.
        // Re-sending M1 → dispatches again.
        call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
        wait_for_count(&calls.react, 4, POLL_BUDGET).await;
    }

    #[tokio::test]
    async fn allowlisted_dispatch_emits_play_reaction() {
        let (bridge_url, _task, calls) = spawn_bridge_stub().await;
        let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

        let resp = call_handler(state, payload("allowed@g.us", "MX", "stop")).await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);

        wait_for_count(&calls.react, 1, POLL_BUDGET).await;
        let reacts = calls.react.lock().unwrap().clone();
        let body = &reacts[0];
        assert_eq!(body["message_id"].as_str(), Some("MX"));
        assert_eq!(body["chat_jid"].as_str(), Some("allowed@g.us"));
        // Successful dispatch → ▶️ glyph.
        assert_eq!(body["emoji"].as_str(), Some("\u{25b6}\u{fe0f}"));
        // No prose payload emitted by the playback-control "stop" path,
        // so /api/send must not be called.
        assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
    }

    #[tokio::test]
    async fn dispatch_failure_emits_cross_reaction() {
        // ShoppingListSkill's regex claim fires on "add X to the shopping
        // list"; the dispatch path then validates RADIOBOX_SHOPPING_LIST_
        // GROUP_JID is non-empty. With it left empty in test_config(), the
        // dispatch returns SkillFailure → the inbound handler must emit
        // a ❌ reaction.
        let (bridge_url, _task, calls) = spawn_bridge_stub().await;
        let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

        let resp = call_handler(
            state,
            payload("allowed@g.us", "MF", "add bread to the shopping list"),
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);

        wait_for_count(&calls.react, 1, POLL_BUDGET).await;
        let reacts = calls.react.lock().unwrap().clone();
        let body = &reacts[0];
        assert_eq!(body["message_id"].as_str(), Some("MF"));
        // ❌ glyph, not ▶️.
        assert_eq!(body["emoji"].as_str(), Some("\u{274c}"));
        // No prose-reply on failure path.
        assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
    }

    #[tokio::test]
    async fn react_bridge_failure_does_not_change_dispatch_outcome() {
        // Bridge returns 5xx for /api/react. The handler must still ack
        // the webhook 200 OK (immediately, before dispatch) and the
        // background fan-out must attempt the react exactly once, log
        // at warn, and not retry. The bridge stays around for the
        // assertion via `_task`.
        let calls = BridgeCalls::default();
        let react_calls = calls.react.clone();
        let app = Router::new().route(
            "/api/react",
            post(move |Json(body): Json<Value>| {
                let calls = react_calls.clone();
                async move {
                    calls.lock().unwrap().push(body);
                    (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "bridge down")
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let _task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let state = make_test_state(format!("http://{addr}"), "allowed@g.us", 256).await;
        let resp = call_handler(state, payload("allowed@g.us", "M9", "stop")).await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);

        let body_bytes = axum::body::to_bytes(resp.into_body(), 1_000_000)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        // New ack-then-dispatch envelope: `accepted: true`. The fan-out's
        // dispatch result is logged, not surfaced to the bridge.
        assert_eq!(body["accepted"], serde_json::json!(true));

        wait_for_count(&calls.react, 1, POLL_BUDGET).await;
        // No second attempt — the bridge-side react is not retried.
        assert_count_stays_at(&calls.react, 1, QUIESCE_BUDGET).await;
    }

    #[tokio::test]
    async fn malformed_payload_returns_400_so_bridge_does_not_retry() {
        let (bridge_url, _task, _calls) = spawn_bridge_stub().await;
        let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

        // Simulate a malformed JSON by passing the rejection variant.
        // We can't easily build a `JsonRejection` value, so cover the path
        // by hitting the handler through the router with a bad body.
        let app = crate::http::router(state);
        use tower::ServiceExt;
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/whatsapp/inbound")
            .header("content-type", "application/json")
            .body(axum::body::Body::from("{not json"))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn lru_returns_true_on_first_seen_then_false_on_dup() {
        let mut lru = DedupLru::new(8);
        assert!(lru.check_and_insert("M1"));
        assert!(!lru.check_and_insert("M1"));
        assert!(lru.check_and_insert("M2"));
        assert!(!lru.check_and_insert("M2"));
    }

    #[test]
    fn lru_evicts_oldest_when_full() {
        let mut lru = DedupLru::new(2);
        assert!(lru.check_and_insert("M1"));
        assert!(lru.check_and_insert("M2"));
        // cap=2 full; inserting M3 evicts M1 (oldest).
        assert!(lru.check_and_insert("M3"));
        assert_eq!(lru.len(), 2);
        // M2 is still resident — dup.
        assert!(!lru.check_and_insert("M2"));
        // M1 was evicted: re-inserting returns true. That insert
        // evicts M2 (now the oldest), leaving [M3, M1].
        assert!(lru.check_and_insert("M1"));
        // M3 is still resident — dup.
        assert!(!lru.check_and_insert("M3"));
        // M2 was evicted in the previous step.
        assert!(lru.check_and_insert("M2"));
    }

    #[test]
    fn lru_capacity_floors_at_one() {
        let mut lru = DedupLru::new(0);
        assert_eq!(lru.capacity(), 1);
        assert!(lru.check_and_insert("M1"));
        assert!(lru.check_and_insert("M2")); // evicts M1
        assert!(lru.check_and_insert("M1")); // re-inserts (M1 was evicted)
    }

    /// Satellite stub recording the canned ids POSTed to `/play-canned/<id>`.
    async fn spawn_canned_satellite_stub() -> (
        String,
        tokio::task::JoinHandle<()>,
        Arc<StdMutex<Vec<String>>>,
    ) {
        let ids: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
        let tracked = ids.clone();
        let app = Router::new().route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let tracked = tracked.clone();
                    async move {
                        tracked.lock().unwrap().push(id.clone());
                        (
                            axum::http::StatusCode::ACCEPTED,
                            Json(serde_json::json!({ "id": id, "dispatched": true })),
                        )
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), task, ids)
    }

    /// Regression for the issue-01 confirmation-seam migration: a
    /// confirmation-bearing skill dispatched via WhatsApp must now BOTH speak
    /// its ack in the kitchen (canned WAV via `/play-canned/<id>`) AND fan the
    /// confirmation text out to the group chat. Before the migration the
    /// WhatsApp path read a dead `tts_fallback_phrase` field and did neither
    /// for canned timer acks.
    #[tokio::test]
    async fn confirmation_bearing_skill_dispatches_canned_wav_and_wa_reply() {
        let (bridge_url, _bridge_task, bridge_calls) = spawn_bridge_stub().await;
        let (sat_url, _sat_task, canned_ids) = spawn_canned_satellite_stub().await;

        // TTS on + not-dry-run so the satellite client actually POSTs;
        // timers on so `set a 10 minute timer` yields a canned confirmation.
        let mut cfg = test_config(bridge_url, "allowed@g.us", 256);
        cfg.dry_run = false;
        cfg.tts_enabled = true;
        cfg.timers_enabled = true;
        cfg.satellite_url = sat_url;
        let state = ServerState::new(cfg).expect("ServerState");

        let resp = call_handler(
            state.clone(),
            payload("allowed@g.us", "M1", "set a 10 minute timer"),
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);

        // Kitchen mirror: the bare canned id was dispatched to the satellite.
        let deadline = std::time::Instant::now() + POLL_BUDGET;
        loop {
            if canned_ids.lock().unwrap().first().map(String::as_str)
                == Some("timer-set-10-minutes")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "satellite never received /play-canned/timer-set-10-minutes; got {:?}",
                canned_ids.lock().unwrap()
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        // WhatsApp fan-out: the confirmation text landed in the group chat.
        wait_for_count(&bridge_calls.send, 1, POLL_BUDGET).await;
        let sent = bridge_calls.send.lock().unwrap();
        let body = sent.first().expect("one /api/send");
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some("Timer set for 10 minutes"),
            "WhatsApp reply must carry the confirmation text; got {body:?}"
        );
        assert!(!state.timer_service.snapshot().is_empty());
    }
}
