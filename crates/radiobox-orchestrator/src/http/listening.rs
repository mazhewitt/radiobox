use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::confirmation::dispatch_confirmation;
use crate::resolve;
use crate::server::ServerState;
use crate::spotify::Provider;
use crate::tts::TtsDiagnostic;

use super::attach_tts_diagnostic;
use super::errors::{map_resolve_error, voice_error_response_with_policy, AppError};
use super::ok;

pub(super) async fn post_listening_start(
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, AppError> {
    // Unified-barge-in: when a chime is active, attenuate the chime sink
    // ~20 dB instead of pausing the resolver. The user's barge-in command
    // would otherwise be drowned out. The chime context override that
    // claims bare `stop` for chime silence is preserved (chime.silence()
    // path), so `hey jarvis stop` while a chime fires still silences the
    // chime via the existing handling — not via this branch.
    //
    // The chime branch does not arm the playback-intent watchdog: nothing
    // is paused on the playback side, so end-of-listen has no resume to
    // run. The chime-restore counterpart lives in `chime.restore_after_
    // listen()` and is independent of `PlaybackIntent`.
    if state.chime.is_active() {
        match crate::satellite_client::chime_duck(state.config.as_ref(), 20).await {
            Ok(ducked) => {
                if ducked {
                    state.chime.mark_ducked_for_listen();
                } else {
                    tracing::warn!(
                        "listening/start: chime was active but satellite reports no chime to duck"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "listening/start: chime_duck failed; capture will proceed with chime at full volume"
                );
            }
        }
        return Ok(ok(
            Some("listening_start"),
            json!({
                "paused": false,
                "chime_ducked": true,
            }),
        ));
    }

    // Mint the per-window listen token and arm the watchdog backstop
    // BEFORE the actual pause call. The token feeds back to the satellite
    // in the response body so it can be echoed on `/listen` and
    // `/listening/cancel`. Arming up-front means a pause-call failure
    // (which we 5xx on for BBC) still has a watchdog to release the
    // duck if the satellite never POSTs.
    let token = state
        .listen_token_counter
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    *state.current_listen_token.write().await = Some(token);
    // PlaybackIntent transition only fires when prior was Playing —
    // Idle / UserStopped / ListenDucked are preserved so end_listen
    // routes correctly.
    let _ducked = crate::playback_intent::enter_listen_ducked(&state, token).await;
    arm_listen_watchdog(state.clone(), token);

    // Provider-aware barge-in: when Spotify owns playback, pause via
    // the Spotify Web API — the resolver only knows about BBC content
    // (mpv), so calling resolve::pause would be a no-op while the
    // Spotify Connect stream kept playing over the user's voice.
    // Pause failures are logged but don't fail /listening/start;
    // capture still runs.
    let provider = *state.current_provider.read().await;
    if provider == Provider::Spotify {
        let paused = match state.spotify_client.pause().await {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(
                    target: "spotify",
                    error = ?err,
                    "listening_start: spotify pause failed; capture proceeds with music at full volume"
                );
                false
            }
        };
        return Ok(ok(
            Some("listening_start"),
            json!({
                "paused": paused,
                "source": "spotify",
                "listen_token": token,
            }),
        ));
    }

    let envelope = resolve::pause(state.config.as_ref())
        .await
        .map_err(|err| map_resolve_error("listening_start", err))?;
    let paused = envelope.state == "paused";
    Ok(ok(
        Some("listening_start"),
        json!({
            "paused": paused,
            "state": envelope.state,
            "title": envelope.title,
            "listen_token": token,
        }),
    ))
}

/// Request body for `POST /listening/cancel`. The token is optional —
/// older satellite builds (or callers that didn't capture the
/// `/listening/start` response) may POST an empty `{}`, in which case the
/// orchestrator treats the cancel as referring to whatever window is
/// currently active. Per the playback-intent-state-machine spec.
#[derive(Debug, Default, serde::Deserialize)]
pub(super) struct ListeningCancelRequest {
    #[serde(default)]
    token: Option<u64>,
}

pub(super) async fn post_listening_cancel(
    State(state): State<Arc<ServerState>>,
    payload: Option<Json<ListeningCancelRequest>>,
) -> impl IntoResponse {
    let token = payload.and_then(|Json(body)| body.token);
    crate::playback_intent::end_listen(&state, token).await;
    // Chime-restore counterpart for the cancel path: if the listen
    // window was the chime-duck variant (no token armed), end_listen is
    // a no-op for PlaybackIntent but the chime sink still needs
    // restoring. Idempotent — safe to call when no duck is owed.
    state.chime.restore_after_listen().await;
    (StatusCode::OK, Json(json!({})))
}

/// Arm the per-listen-window watchdog. After
/// `config.listen_watchdog_ms`, if the listen window is still active
/// (`current_listen_token == Some(token)`), call `end_listen` to release
/// the duck. Stale firings (token mismatch — a later `/listening/start`
/// minted a new token, or another end path already cleared the active
/// window) are logged at DEBUG and exit without side effects. See
/// `openspec/changes/playback-intent-state-machine/design.md` D3 / D4.
fn arm_listen_watchdog(state: Arc<ServerState>, token: u64) {
    let watchdog_ms = state.config.listen_watchdog_ms;
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(watchdog_ms)).await;
        let current = *state.current_listen_token.read().await;
        if current == Some(token) {
            tracing::warn!(
                token,
                watchdog_ms,
                "listen_watchdog_fired; treating listen window as abandoned"
            );
            crate::playback_intent::end_listen(&state, Some(token)).await;
        } else {
            tracing::debug!(
                token,
                ?current,
                "listen_watchdog_stale; another end path already closed the window"
            );
        }
    });
}

pub async fn attempt_implicit_unpause(state: &Arc<ServerState>) {
    // Mirror the listening_start branch: if Spotify owns playback,
    // resume via the Spotify Web API. resolve::unpause would only
    // touch the resolver/mpv path and leave Spotify paused.
    let provider = *state.current_provider.read().await;
    if provider == Provider::Spotify {
        if let Err(err) = state.spotify_client.resume().await {
            tracing::warn!(
                target: "spotify",
                error = %err,
                "implicit unpause (spotify) failed; audio may remain paused"
            );
        }
        return;
    }
    if let Err(err) = resolve::unpause(state.config.as_ref()).await {
        tracing::warn!(error = %err, "implicit unpause failed; audio may remain paused");
    }
}

/// Speak the result's `tts_fallback_phrase` via Piper when no canned
/// WAV was emitted. voice-timers §5.5: timer commands at unusual
/// durations (e.g. 47-min) and `query_timer` ("4 minutes 5 seconds
/// remaining") fall back to live Piper synthesis. Mutates `result` to
/// attach the TTS diagnostic.
pub async fn maybe_speak_tts_fallback(state: &Arc<ServerState>, result: &mut Value) {
    let canned = result.get("canned_ack");
    let phrase = result.get("tts_fallback_phrase").and_then(Value::as_str);
    let needs_piper = matches!(canned, Some(Value::Null) | None) && phrase.is_some();
    if !needs_piper {
        return;
    }
    let text = phrase.unwrap().to_string();
    let tts = dispatch_confirmation(state, &text).await;
    attach_tts_diagnostic(result, tts);
}

// Early `/listen` failures still need to release any prior
// `/listening/start` pause — but only if the prior state was
// `ListenDucked`. After "Jarvis, stop", a transient error on the next
// turn must not resurrect the audio the user just turned off; the
// PlaybackIntent state machine enforces that.
pub(super) async fn finalize_listen_error(
    state: &Arc<ServerState>,
    error: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    existing_error_tts: Option<TtsDiagnostic>,
    should_speak_error_tts: bool,
) -> Response {
    let response = voice_error_response_with_policy(
        state,
        error,
        confirmation_tts,
        existing_error_tts,
        should_speak_error_tts,
    )
    .await;
    crate::playback_intent::end_listen(state, None).await;
    // Unified-barge-in: same chime-restore policy on the error path.
    state.chime.restore_after_listen().await;
    response
}
