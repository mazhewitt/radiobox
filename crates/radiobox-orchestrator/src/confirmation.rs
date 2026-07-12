//! Confirmation voice dispatch — canned WAV via satellite, falling back to
//! Piper TTS.
//!
//! This is the single seam that decides how a confirmation phrase is spoken:
//! if the text maps to a baked canned id (see [`crate::canned_lookup`]), the
//! satellite plays the WAV directly; otherwise Piper synthesises it. Errors
//! (canned 404 / RPC failure / TTS disabled) collapse cleanly into the
//! TTS path or `None`.
//!
//! Skills (post-S2) emit a `SkillOutcome` carrying the confirmation text;
//! the router calls [`dispatch_confirmation`] once. Keeping the decision tree
//! here means future deepening (folding `canned_lookup` / `satellite_client` /
//! `tts` into a single Confirmation module) edits one place.

use std::sync::Arc;

use radiobox_common::span::{current_turn_id, SpanGuard};
use uuid::Uuid;

use crate::server::ServerState;
use crate::tts::TtsDiagnostic;

async fn speak_for_voice(state: &Arc<ServerState>, text: &str) -> Option<TtsDiagnostic> {
    let tts_client = state.tts_client.as_ref()?;
    // Orchestrator-side Piper gate (design Decision 7): Piper prose never
    // reaches the satellite, so the satellite cannot gate it. If a newer
    // turn has superseded this one between dispatch and synthesis, skip
    // Piper entirely — speaking it now would collide with the fresher
    // answer on the speaker. `0` (unstamped) is never gated.
    //
    // TOCTOU note: this reads the task-local epoch, then awaits the live
    // `Conversation` epoch — a wake firing between the two reads can advance
    // the live epoch. That only ever makes the gate MORE likely to skip
    // (a just-superseded turn gets caught), never less; the gate is
    // best-effort liveness, not a hard mutex boundary. Piper synthesis is
    // ~100–500 ms, far wider than this window, so a barge-in that races the
    // lock acquisition is well within the design's tolerance.
    let turn_epoch = crate::conversation::current_turn_epoch();
    if turn_epoch > 0 && turn_epoch < state.conversation.epoch().await {
        tracing::info!(
            event = "tts.skipped_superseded",
            turn_epoch,
            "Piper synthesis skipped: turn superseded by a newer epoch before it could speak"
        );
        return Some(TtsDiagnostic::skipped_superseded());
    }
    // Piper-rendered prose does NOT route through the satellite, so the
    // satellite's deferred speech ack would collide on top of the answer
    // at `T_end + RADIOBOX_ACK_GRACE_MS`. Suppress it via a best-effort
    // fire-and-forget POST /cancel-ack before invoking Piper. Failures
    // (transport / non-2xx) are logged WARN but never block or fail the
    // Piper call — the cancel is a hint, the prose is the actual answer.
    let satellite = state.satellite_client.clone();
    // NB: this spawned task does NOT inherit the turn-epoch task-local
    // (tokio::spawn starts a fresh task). That is intentional and safe:
    // `cancel_ack` carries no epoch and is an unconditional best-effort
    // suppression hint. Any FUTURE epoch-aware call added inside this spawn
    // must capture `current_turn_epoch()` before the spawn (see the
    // on_demand "Searching" interstitial for the pattern) — it cannot read
    // the epoch from in here.
    tokio::spawn(async move {
        if let Err(err) = satellite.cancel_ack().await {
            tracing::warn!(
                event = "ack.cancel_failed",
                error = %err,
                "satellite /cancel-ack failed; the deferred ack may collide with prose"
            );
        }
    });
    // wake-speaker-warmup: a NON-WAKE spoken turn (WhatsApp / `/say`) has no
    // preceding wake, so the satellite never warmed the amp — request a Piper
    // lead-in when the gate is likely closed. Wake-path prose leaves the
    // task-local unset and the reply is byte-identical to before.
    let warmup_lead_in =
        crate::conversation::warmup_eligible() && state.should_warmup_lead_in().await;
    Some(
        match tts_client.speak_with_warmup(text, warmup_lead_in).await {
            Ok(response) => {
                state.note_kitchen_signal();
                TtsDiagnostic::success(response)
            }
            Err(error) => TtsDiagnostic::failure(error),
        },
    )
}

/// Dispatch canned phrase `id` to the satellite and return a diagnostic with
/// `voice="canned"`. On 404/503 or transport error, log `tts.canned_fallback`
/// and return None so the caller can fall through to the Piper TTS path.
async fn try_canned_by_id(state: &Arc<ServerState>, id: &str) -> Option<TtsDiagnostic> {
    // Respect the global TTS disable flag — when TTS is off, neither Piper
    // nor the canned short-circuit may emit a diagnostic.
    state.tts_client.as_ref()?;
    let started = std::time::Instant::now();
    match state.satellite_client.play_canned(id).await {
        Ok(()) => {
            // wake-speaker-warmup: a canned reply is kitchen signal too — feed
            // the recently-played tracker so a rapid follow-up non-wake turn
            // inside the skip window doesn't re-warm an already-open gate.
            state.note_kitchen_signal();
            let duration_ms = started.elapsed().as_millis() as u64;
            Some(TtsDiagnostic {
                attempted: true,
                success: true,
                duration_ms: Some(duration_ms),
                audio_out: None,
                voice: Some("canned".to_string()),
                chars: None,
                error: None,
            })
        }
        Err(crate::satellite_client::SatelliteError::NotFound { .. }) => {
            tracing::warn!(
                event = "tts.canned_fallback",
                id = id,
                reason = "unknown_canned_id",
                "satellite canned WAV unavailable; falling back to Piper"
            );
            None
        }
        Err(crate::satellite_client::SatelliteError::ServiceUnavailable { .. }) => {
            tracing::warn!(
                event = "tts.canned_fallback",
                id = id,
                reason = "manifest_empty",
                "satellite canned WAV unavailable; falling back to Piper"
            );
            None
        }
        Err(err) => {
            tracing::warn!(
                event = "tts.canned_fallback",
                id = id,
                reason = "satellite_rpc_error",
                error = %err,
                "satellite RPC failed; falling back to Piper"
            );
            None
        }
    }
}

/// Speak a confirmation phrase, preferring a satellite-baked canned WAV when
/// available. Emits an `orch.tts.confirm` span around the call.
///
/// Confirmation phrases that match a baked canned WAV (see
/// [`crate::canned_lookup`]) are dispatched satellite-side via
/// `/play-canned/<id>` instead of going through Piper. On 404/503/RPC failure
/// the caller falls back to Piper — the diagnostic shape is identical except
/// `voice="canned"` for the short-circuit path.
pub async fn dispatch_confirmation(state: &Arc<ServerState>, text: &str) -> Option<TtsDiagnostic> {
    let id = crate::canned_lookup::canned_id_for(text);
    dispatch_confirmation_impl(state, text, id).await
}

/// Speak a skill's structured [`Confirmation`], honouring an explicit
/// `canned_id_hint` before falling back to a text→id lookup. Skills that can
/// name their canned WAV directly (e.g. the timer's per-duration ids, which
/// aren't keyed on confirmation text) set the hint via
/// [`Confirmation::with_canned`]; everything else leaves it `None` and behaves
/// exactly like [`dispatch_confirmation`].
pub async fn dispatch_confirmation_hinted(
    state: &Arc<ServerState>,
    confirmation: &radiobox_voice::skill::Confirmation,
) -> Option<TtsDiagnostic> {
    let id = confirmation
        .canned_id_hint
        .as_deref()
        .or_else(|| crate::canned_lookup::canned_id_for(&confirmation.text));
    dispatch_confirmation_impl(state, &confirmation.text, id).await
}

/// Shared confirmation dispatch: try the resolved canned `id` (if any) via the
/// satellite, else/on-fallback synthesise `text` via Piper. Emits the
/// `orch.tts.confirm` span around the whole decision.
async fn dispatch_confirmation_impl(
    state: &Arc<ServerState>,
    text: &str,
    id: Option<&str>,
) -> Option<TtsDiagnostic> {
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.tts.confirm", turn_id);
    let result = match id {
        Some(id) => match try_canned_by_id(state, id).await {
            Some(diag) => Some(diag),
            None => speak_for_voice(state, text).await,
        },
        None => speak_for_voice(state, text).await,
    };
    span.end(result.as_ref().map_or(false, |d| d.success));
    result
}

/// Speak an error message via Piper. Emits an `orch.tts.error` span around
/// the call. There is no canned short-circuit for errors today — every error
/// phrase goes through Piper.
pub async fn speak_error(state: &Arc<ServerState>, text: &str) -> Option<TtsDiagnostic> {
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.tts.error", turn_id);
    let result = speak_for_voice(state, text).await;
    span.end(result.as_ref().map_or(false, |d| d.success));
    result
}

#[cfg(test)]
mod tests {
    use super::{dispatch_confirmation, speak_error};
    use crate::config::Config;
    use crate::server::ServerState;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn cfg_with_satellite(satellite_url: String, tts_url: String) -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false,
            tts_url,
            tts_enabled: true,
            tts_timeout_secs: 5,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir()
                .join(format!("radiobox-test-timer-{}.json", uuid::Uuid::new_v4())),
            satellite_url,
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: true,
            asr_url: "http://127.0.0.1:8645".to_string(),
            asr_timeout_ms: 500,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir().join(format!(
                "radiobox-test-activations-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 100,
            activations_max_wav_bytes: 400_000,
            wake_phrase_strip_regex: String::new(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-test-preferences-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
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

    async fn spawn(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{}", addr)
    }

    async fn spawn_satellite_202() -> (String, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let tracked = calls.clone();
        let router = Router::new().route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let tracked = tracked.clone();
                    async move {
                        tracked.lock().unwrap().push(id.clone());
                        (
                            axum::http::StatusCode::ACCEPTED,
                            Json(json!({ "id": id, "dispatched": true })),
                        )
                    }
                },
            ),
        );
        (spawn(router).await, calls)
    }

    async fn spawn_satellite_404() -> String {
        let router = Router::new().route(
            "/play-canned/:id",
            post(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    (
                        axum::http::StatusCode::NOT_FOUND,
                        Json(json!({ "error": "unknown_canned_id", "id": id })),
                    )
                },
            ),
        );
        spawn(router).await
    }

    /// Track every call made to the mock satellite so tests can assert on
    /// both `/play-canned/<id>` and `/cancel-ack` (Section 3 of the
    /// cancel-deferred-ack-on-piper-fallback change).
    ///
    /// `cancel_ack_at` and `piper_speak_at` carry monotonic timestamps
    /// (relative to a per-test instant) so we can assert the spec's
    /// "cancel-before-Piper" ordering rather than mere co-occurrence.
    #[derive(Default)]
    struct SatelliteCalls {
        play_canned: Vec<String>,
        cancel_ack: usize,
        cancel_ack_at: Option<std::time::Instant>,
    }

    /// Mock satellite that answers both endpoints:
    /// - `/play-canned/<id>` → 202 (records the id)
    /// - `/cancel-ack`       → 202 (counts the call)
    async fn spawn_satellite_full_202() -> (String, Arc<Mutex<SatelliteCalls>>) {
        let calls = Arc::new(Mutex::new(SatelliteCalls::default()));
        let canned_tracked = calls.clone();
        let cancel_tracked = calls.clone();
        let router = Router::new()
            .route(
                "/play-canned/:id",
                post(
                    move |axum::extract::Path(id): axum::extract::Path<String>| {
                        let tracked = canned_tracked.clone();
                        async move {
                            tracked.lock().unwrap().play_canned.push(id.clone());
                            (
                                axum::http::StatusCode::ACCEPTED,
                                Json(json!({ "id": id, "dispatched": true })),
                            )
                        }
                    },
                ),
            )
            .route(
                "/cancel-ack",
                post(move || {
                    let tracked = cancel_tracked.clone();
                    async move {
                        let mut guard = tracked.lock().unwrap();
                        guard.cancel_ack += 1;
                        guard.cancel_ack_at = Some(std::time::Instant::now());
                        axum::http::StatusCode::ACCEPTED
                    }
                }),
            );
        (spawn(router).await, calls)
    }

    /// Satellite mock where `/play-canned/:id` returns 404 (covers the
    /// canned-id-known-but-WAV-missing scenario from the spoken-response
    /// spec) and `/cancel-ack` returns 202. Used to exercise the spec
    /// scenario "Piper fallback after canned 404 issues cancel-ack."
    async fn spawn_satellite_canned_404_cancel_202() -> (String, Arc<Mutex<SatelliteCalls>>) {
        let calls = Arc::new(Mutex::new(SatelliteCalls::default()));
        let cancel_tracked = calls.clone();
        let router = Router::new()
            .route(
                "/play-canned/:id",
                post(
                    |axum::extract::Path(id): axum::extract::Path<String>| async move {
                        (
                            axum::http::StatusCode::NOT_FOUND,
                            Json(json!({ "error": "unknown_canned_id", "id": id })),
                        )
                    },
                ),
            )
            .route(
                "/cancel-ack",
                post(move || {
                    let tracked = cancel_tracked.clone();
                    async move {
                        let mut guard = tracked.lock().unwrap();
                        guard.cancel_ack += 1;
                        guard.cancel_ack_at = Some(std::time::Instant::now());
                        axum::http::StatusCode::ACCEPTED
                    }
                }),
            );
        (spawn(router).await, calls)
    }

    /// Same as `spawn_satellite_full_202` but `/cancel-ack` returns 500
    /// so test 3.4 can verify the failure doesn't propagate.
    async fn spawn_satellite_cancel_500() -> (String, Arc<Mutex<SatelliteCalls>>) {
        let calls = Arc::new(Mutex::new(SatelliteCalls::default()));
        let cancel_tracked = calls.clone();
        let router = Router::new().route(
            "/cancel-ack",
            post(move || {
                let tracked = cancel_tracked.clone();
                async move {
                    let mut guard = tracked.lock().unwrap();
                    guard.cancel_ack += 1;
                    guard.cancel_ack_at = Some(std::time::Instant::now());
                    (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom")
                }
            }),
        );
        (spawn(router).await, calls)
    }

    /// Poll the calls struct until `pred` returns true, up to `deadline`.
    /// Used to wait for the fire-and-forget cancel spawn to land — the
    /// HTTP request is initiated before `dispatch_confirmation` returns
    /// but may complete a few ms later.
    async fn wait_for(calls: &Arc<Mutex<SatelliteCalls>>, pred: impl Fn(&SatelliteCalls) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if pred(&calls.lock().unwrap()) {
                return;
            }
            if std::time::Instant::now() >= deadline {
                let snap = calls.lock().unwrap();
                panic!(
                    "wait_for timed out: play_canned={:?} cancel_ack={}",
                    snap.play_canned, snap.cancel_ack
                );
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn spawn_piper_stub() -> (String, Arc<Mutex<usize>>) {
        let count = Arc::new(Mutex::new(0usize));
        let tracked = count.clone();
        let router = Router::new().route(
            "/speak",
            post(move |Json(_): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    *tracked.lock().unwrap() += 1;
                    Json(json!({
                        "success": true,
                        "duration_ms": 1234,
                        "audio_out": "default",
                        "voice": "en_GB-northern_english_male-medium",
                        "chars": 18,
                    }))
                }
            }),
        );
        (spawn(router).await, count)
    }

    /// Piper stub that records a monotonic timestamp on each `/speak`
    /// call so the ordering test can assert cancel-before-Piper. Also
    /// sleeps `delay` before responding — used to widen the window for
    /// the spawned cancel to land before the speak request, making the
    /// ordering assertion non-racy.
    async fn spawn_piper_stub_timestamped(
        delay: Duration,
    ) -> (String, Arc<Mutex<Option<std::time::Instant>>>) {
        let at = Arc::new(Mutex::new(None::<std::time::Instant>));
        let tracked = at.clone();
        let router = Router::new().route(
            "/speak",
            post(move |Json(_): Json<Value>| {
                let tracked = tracked.clone();
                let delay = delay;
                async move {
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    *tracked.lock().unwrap() = Some(std::time::Instant::now());
                    Json(json!({
                        "success": true,
                        "duration_ms": 1234,
                        "audio_out": "default",
                        "voice": "en_GB-northern_english_male-medium",
                        "chars": 18,
                    }))
                }
            }),
        );
        (spawn(router).await, at)
    }

    /// Piper stub that records each `/speak` request body so tests can assert
    /// the `warmup_lead_in` flag (wake-speaker-warmup).
    async fn spawn_piper_stub_capture() -> (String, Arc<Mutex<Vec<Value>>>) {
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let tracked = bodies.clone();
        let router = Router::new().route(
            "/speak",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    tracked.lock().unwrap().push(body);
                    Json(json!({
                        "success": true, "duration_ms": 1234,
                        "audio_out": "default",
                        "voice": "en_GB-northern_english_male-medium", "chars": 18,
                    }))
                }
            }),
        );
        (spawn(router).await, bodies)
    }

    #[tokio::test]
    async fn non_wake_prose_requests_warmup_lead_in() {
        // A non-wake turn (WhatsApp / `/say`, modelled by the `with_warmup_eligible`
        // scope) with warm-up enabled and nothing playing must ask Piper for a
        // lead-in so the reply is audible from its first phoneme.
        let (sat_url, _sat) = spawn_satellite_full_202().await;
        let (piper_url, bodies) = spawn_piper_stub_capture().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());
        state.set_warmup_lead_in_enabled(true);

        crate::conversation::with_warmup_eligible(dispatch_confirmation(
            &state,
            "Now playing Front Row", // non-canned → Piper
        ))
        .await
        .expect("Piper diagnostic");

        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(
            bodies[0]["warmup_lead_in"], true,
            "non-wake prose must request a warm-up lead-in"
        );
    }

    #[tokio::test]
    async fn speak_error_under_eligible_scope_requests_warmup() {
        // The lights/error path speaks via `speak_error` from a detached
        // `tokio::spawn` that re-establishes `with_warmup_eligible`. Verify
        // `speak_error` honours the task-local so that re-establishment works.
        let (sat_url, _sat) = spawn_satellite_full_202().await;
        let (piper_url, bodies) = spawn_piper_stub_capture().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());
        state.set_warmup_lead_in_enabled(true);

        crate::conversation::with_warmup_eligible(speak_error(&state, "kitchen lights on"))
            .await
            .expect("Piper diagnostic");

        assert_eq!(bodies.lock().unwrap()[0]["warmup_lead_in"], true);
    }

    #[tokio::test]
    async fn wake_prose_has_no_warmup_lead_in() {
        // A wake-path turn (no `with_warmup_eligible` scope) must NOT request a
        // lead-in — the satellite already warmed the amp at wake. Byte-identical
        // to the pre-feature contract.
        let (sat_url, _sat) = spawn_satellite_full_202().await;
        let (piper_url, bodies) = spawn_piper_stub_capture().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());
        state.set_warmup_lead_in_enabled(true); // enabled, but not eligible

        dispatch_confirmation(&state, "Now playing Front Row")
            .await
            .expect("Piper diagnostic");

        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(
            bodies[0]["warmup_lead_in"], false,
            "wake-path prose must not request a lead-in"
        );
    }

    #[tokio::test]
    async fn non_wake_prose_no_lead_in_when_disabled() {
        // Eligible scope, but the feature is disabled → no lead-in.
        let (sat_url, _sat) = spawn_satellite_full_202().await;
        let (piper_url, bodies) = spawn_piper_stub_capture().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());
        // warm-up disabled by default.

        crate::conversation::with_warmup_eligible(dispatch_confirmation(
            &state,
            "Now playing Front Row",
        ))
        .await
        .expect("Piper diagnostic");

        assert_eq!(bodies.lock().unwrap()[0]["warmup_lead_in"], false);
    }

    #[tokio::test]
    async fn canned_match_skips_piper_and_calls_satellite() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        let diag = dispatch_confirmation(&state, "Playing BBC Radio 4")
            .await
            .expect("canned diagnostic");
        assert!(diag.success);
        assert_eq!(diag.voice.as_deref(), Some("canned"));
        assert_eq!(*piper_count.lock().unwrap(), 0, "Piper must not be called");
        assert_eq!(
            sat_calls.lock().unwrap().as_slice(),
            &["playing_radio_4".to_string()]
        );
    }

    #[tokio::test]
    async fn satellite_404_falls_back_to_piper() {
        let sat_url = spawn_satellite_404().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        let diag = dispatch_confirmation(&state, "Playing BBC Radio 4")
            .await
            .expect("Piper diagnostic on fallback");
        assert!(diag.success);
        assert_eq!(
            diag.voice.as_deref(),
            Some("en_GB-northern_english_male-medium"),
            "voice must be Piper, not canned"
        );
        assert_eq!(*piper_count.lock().unwrap(), 1, "Piper called exactly once");
    }

    #[tokio::test]
    async fn non_canned_text_calls_piper_directly() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        let diag = dispatch_confirmation(&state, "Now playing Front Row")
            .await
            .expect("Piper diagnostic");
        assert!(diag.success);
        assert_eq!(
            diag.voice.as_deref(),
            Some("en_GB-northern_english_male-medium")
        );
        assert_eq!(*piper_count.lock().unwrap(), 1);
        assert!(
            sat_calls.lock().unwrap().is_empty(),
            "satellite must not be called for non-canned text"
        );
    }

    // ---- Section 3: cancel-ack on the Piper-fallback path ----

    #[tokio::test]
    async fn piper_fallback_path_issues_cancel_ack_before_piper(/* task 3.1 */) {
        let (sat_url, sat_calls) = spawn_satellite_full_202().await;
        // 50 ms Piper delay widens the window so the spawned cancel
        // reliably lands on the satellite before the speak response —
        // exercising the spec's "before invoking Piper" requirement
        // rather than mere co-occurrence.
        let (piper_url, piper_at) = spawn_piper_stub_timestamped(Duration::from_millis(50)).await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        // Dynamic prose with no canned mapping — exercises the Piper
        // fallback decision point.
        let diag = dispatch_confirmation(
            &state,
            "Mr Green collection is next Saturday, the 30th of May.",
        )
        .await
        .expect("Piper diagnostic on fallback");
        assert!(diag.success);

        // …and the orchestrator fired /cancel-ack at the satellite.
        wait_for(&sat_calls, |c| c.cancel_ack >= 1).await;
        let snap = sat_calls.lock().unwrap();
        assert_eq!(snap.cancel_ack, 1, "expected exactly one cancel-ack");
        assert!(
            snap.play_canned.is_empty(),
            "no /play-canned on the Piper-fallback path; got {:?}",
            snap.play_canned,
        );

        // Ordering assertion: cancel must arrive before the Piper /speak.
        let cancel_at = snap.cancel_ack_at.expect("cancel timestamp recorded");
        let speak_at = piper_at
            .lock()
            .unwrap()
            .expect("Piper /speak timestamp recorded");
        assert!(
            cancel_at < speak_at,
            "cancel must land before Piper /speak (cancel_at={cancel_at:?}, speak_at={speak_at:?})",
        );
    }

    #[tokio::test]
    async fn piper_fallback_after_canned_404_issues_cancel_ack() {
        // Spec scenario `Piper fallback after canned 404 issues cancel-ack`:
        // text matches a canned id, but the satellite returns 404
        // (baked WAV missing). The orchestrator falls through to Piper
        // and MUST cancel the deferred ack along the way.
        let (sat_url, sat_calls) = spawn_satellite_canned_404_cancel_202().await;
        let (piper_url, piper_at) = spawn_piper_stub_timestamped(Duration::from_millis(50)).await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        // "Playing BBC Radio 4" maps to `playing_radio_4` in
        // canned_lookup; the mock satellite 404s on that path.
        let diag = dispatch_confirmation(&state, "Playing BBC Radio 4")
            .await
            .expect("Piper diagnostic after canned 404 fallback");
        assert!(diag.success);
        assert_eq!(
            diag.voice.as_deref(),
            Some("en_GB-northern_english_male-medium"),
            "diagnostic voice must be Piper after the canned 404",
        );

        wait_for(&sat_calls, |c| c.cancel_ack >= 1).await;
        let snap = sat_calls.lock().unwrap();
        let cancel_at = snap.cancel_ack_at.expect("cancel timestamp recorded");
        let speak_at = piper_at
            .lock()
            .unwrap()
            .expect("Piper /speak timestamp recorded");
        assert!(
            cancel_at < speak_at,
            "cancel must land before Piper /speak on canned-404 fallback",
        );
    }

    #[tokio::test]
    async fn canned_success_path_does_not_issue_cancel_ack(/* task 3.2 + 3.6 */) {
        let (sat_url, sat_calls) = spawn_satellite_full_202().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        // "Playing BBC Radio 4" maps to `playing_radio_4` per canned_lookup.
        let diag = dispatch_confirmation(&state, "Playing BBC Radio 4")
            .await
            .expect("canned diagnostic");
        assert_eq!(diag.voice.as_deref(), Some("canned"));
        assert_eq!(*piper_count.lock().unwrap(), 0, "Piper not called");

        // Give any (incorrectly spawned) cancel a chance to land — then
        // verify it never did. 200 ms is comfortably more than a
        // localhost HTTP round-trip even under CI load; if a stray spawn
        // exists it will land in this window.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let snap = sat_calls.lock().unwrap();
        assert_eq!(
            snap.cancel_ack, 0,
            "canned-success path must NOT issue /cancel-ack — \
             /play-canned already cancels the deferred ack",
        );
        assert_eq!(snap.play_canned, vec!["playing_radio_4".to_string()]);
    }

    #[tokio::test]
    async fn speak_error_issues_cancel_ack(/* task 3.3 */) {
        let (sat_url, sat_calls) = spawn_satellite_full_202().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        let diag = speak_error(&state, "I didn't catch that.")
            .await
            .expect("Piper diagnostic from speak_error");
        assert!(diag.success);
        assert_eq!(*piper_count.lock().unwrap(), 1);

        wait_for(&sat_calls, |c| c.cancel_ack >= 1).await;
        assert_eq!(sat_calls.lock().unwrap().cancel_ack, 1);
    }

    #[tokio::test]
    async fn cancel_ack_transport_failure_does_not_affect_piper(/* task 3.4 */) {
        // Satellite /cancel-ack returns 500; Piper still succeeds and the
        // TTS diagnostic must reflect only the Piper attempt.
        let (sat_url, sat_calls) = spawn_satellite_cancel_500().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        let diag = dispatch_confirmation(&state, "The weather today is mild with light showers.")
            .await
            .expect("Piper diagnostic survives cancel failure");
        assert!(
            diag.success,
            "TTS diagnostic must reflect Piper outcome, not the cancel failure",
        );
        assert_eq!(
            diag.voice.as_deref(),
            Some("en_GB-northern_english_male-medium"),
            "diagnostic voice must be Piper, untouched by the cancel error",
        );
        assert_eq!(*piper_count.lock().unwrap(), 1, "Piper still called once");

        // Cancel was attempted (and failed) — verify it was actually
        // dispatched so we know the spawn path ran.
        wait_for(&sat_calls, |c| c.cancel_ack >= 1).await;
    }

    #[tokio::test]
    async fn superseded_piper_prose_is_skipped_at_orchestrator(/* task 2.5 */) {
        // Design Decision 7: Piper prose bypasses the satellite, so the
        // orchestrator gates it. A turn whose epoch is older than the live
        // Conversation epoch must NOT reach Piper — speaking it would
        // collide with the fresher answer on the speaker.
        let (sat_url, _sat_calls) = spawn_satellite_full_202().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        // Advance the live epoch to 2 (two wakes), then run a turn stamped
        // with the stale epoch 1.
        state.conversation.begin_turn().await; // epoch 1
        state.conversation.begin_turn().await; // epoch 2 (supersedes)

        let diag = crate::conversation::with_turn_epoch(async {
            crate::conversation::set_turn_epoch(1);
            dispatch_confirmation(&state, "The weather today is mild with light showers.").await
        })
        .await
        .expect("a diagnostic is returned even when skipped");

        assert_eq!(
            diag.voice.as_deref(),
            Some("skipped_superseded"),
            "stale-epoch prose must be skipped, not spoken",
        );
        assert!(!diag.attempted, "Piper must not have been attempted");
        assert!(!diag.success);
        assert_eq!(
            *piper_count.lock().unwrap(),
            0,
            "Piper /speak must never be called for a superseded turn",
        );
    }

    #[tokio::test]
    async fn current_epoch_piper_prose_is_spoken(/* task 2.5 control */) {
        // Positive control: when the turn's epoch matches the live epoch
        // (no supersede), the gate is transparent and Piper is invoked.
        let (sat_url, _sat_calls) = spawn_satellite_full_202().await;
        let (piper_url, piper_count) = spawn_piper_stub().await;
        let state = Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

        state.conversation.begin_turn().await; // epoch 1 (current)

        let diag = crate::conversation::with_turn_epoch(async {
            crate::conversation::set_turn_epoch(1);
            dispatch_confirmation(&state, "The weather today is mild with light showers.").await
        })
        .await
        .expect("Piper diagnostic for the live turn");

        assert!(diag.success, "current-epoch prose must be spoken");
        assert_eq!(*piper_count.lock().unwrap(), 1, "Piper called exactly once");
    }
}
