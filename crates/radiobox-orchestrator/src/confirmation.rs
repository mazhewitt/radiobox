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
    Some(match tts_client.speak(text).await {
        Ok(response) => TtsDiagnostic::success(response),
        Err(error) => TtsDiagnostic::failure(error),
    })
}

/// If `text` matches a canned phrase id baked on the satellite, dispatch
/// playback there and return a diagnostic with `voice="canned"`. On 404/503
/// or transport error, log `tts.canned_fallback` and return None so the
/// caller can fall through to the Piper TTS path.
async fn try_canned_short_circuit(state: &Arc<ServerState>, text: &str) -> Option<TtsDiagnostic> {
    // Respect the global TTS disable flag — when TTS is off, neither Piper
    // nor the canned short-circuit may emit a diagnostic.
    state.tts_client.as_ref()?;
    let id = crate::canned_lookup::canned_id_for(text)?;
    let started = std::time::Instant::now();
    match state.satellite_client.play_canned(id).await {
        Ok(()) => {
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
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.tts.confirm", turn_id);
    let result = match try_canned_short_circuit(state, text).await {
        Some(diag) => Some(diag),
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
    use super::dispatch_confirmation;
    use crate::config::Config;
    use crate::server::ServerState;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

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
            spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
            listen_watchdog_ms: 20_000,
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
}
