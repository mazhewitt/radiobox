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
    // Wake-detect: begin a new turn — bump the per-turn epoch and mint a
    // fresh session id — BEFORE either barge-in branch (both are a new
    // turn). The epoch is echoed to the satellite in every response body
    // so it can mirror the active epoch and gate stale playback.
    let epoch = state.conversation.begin_turn().await;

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
        match state.satellite_client.duck(20).await {
            Ok(ducked) => {
                if ducked {
                    state.conversation.mark_chime_ducked().await;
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
                "epoch": epoch,
            }),
        ));
    }

    // Mint the per-window listen token, transition `Playing →
    // ListenDucked`, and arm the watchdog — all under one lock in
    // `Conversation::start`. The token feeds back to the satellite in
    // the response body so it can be echoed on `/listen` and
    // `/listening/cancel`. Arming the watchdog up-front means a
    // pause-call failure (which we 5xx on for BBC) still has a
    // backstop to release the duck if the satellite never POSTs.
    let token = state.conversation.start(&state).await;

    // Zone-gated barge-in pause (pipewire-airplay-zones): content on the
    // living_room zone plays in ANOTHER ROOM — it neither drowns the kitchen
    // mic (XVF hardware AEC + physical distance) nor needs pausing for clean
    // capture. Pausing it is also actively harmful: the resolver's AirPlay
    // session follows content, so a pause tears the session down and every
    // wake turns into a ~30 s cold session rebuild on the Onkyo (observed
    // live on the Pi cutover, 2026-06-11). Kitchen content keeps today's
    // pause. A zone-read failure falls back to the kitchen behaviour
    // (pause) — the safe side for capture quality.
    let zone = resolve::get_effective_zone(state.config.as_ref())
        .await
        .ok()
        .flatten();
    if zone == Some(resolve::Zone::LivingRoom) {
        return Ok(ok(
            Some("listening_start"),
            json!({
                "paused": false,
                "zone": "living_room",
                "listen_token": token,
                "epoch": epoch,
            }),
        ));
    }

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
                "epoch": epoch,
            }),
        ));
    }

    let envelope = resolve::pause(state.config.as_ref())
        .await
        .map_err(|err| map_resolve_error("listening_start", err))?;
    let paused = envelope.state == "paused";
    // Switching away (or any wake-duck) pauses BBC at its current position.
    // Snapshot it so a later cold "resume the BBC" can seek back here.
    crate::http::refresh_last_bbc_position(&state, envelope.position_s).await;
    Ok(ok(
        Some("listening_start"),
        json!({
            "paused": paused,
            "state": envelope.state,
            "title": envelope.title,
            "listen_token": token,
            "epoch": epoch,
        }),
    ))
}

/// Request body for `POST /spotify/event` — librespot's `--onevent` hook
/// (relayed by the satellite-side script) reporting a player lifecycle event.
#[derive(Debug, Default, serde::Deserialize)]
pub(super) struct SpotifyEventRequest {
    #[serde(default)]
    event: Option<String>,
}

/// POST /spotify/event — keep `current_provider` truthful for APP-started
/// Spotify (task 4.13 follow-up). The provider tracker was only written by the
/// voice skills, so Spotify started from the phone app (or surviving an
/// orchestrator restart) left it on `Bbc` — the listen-window barge-in then
/// paused idle mpv while Spotify played on (observed live on the Pi
/// 2026-06-11), and `now_playing`/playback-control routed to the wrong
/// provider. librespot's own `playing` event is ground truth that Spotify owns
/// audio now. `paused`/`stopped` are deliberately ignored: the orchestrator
/// cannot distinguish its OWN wake-window Web-API pause from a user pause, and
/// flipping intent on it would break the end-of-listen resume.
pub(super) async fn post_spotify_event(
    State(state): State<Arc<ServerState>>,
    payload: Option<Json<SpotifyEventRequest>>,
) -> impl IntoResponse {
    let event = payload
        .and_then(|Json(body)| body.event)
        .unwrap_or_default();
    if event == "playing" {
        *state.current_provider.write().await = Provider::Spotify;
        state
            .conversation
            .note_provider_playing(Provider::Spotify)
            .await;
    }
    (StatusCode::OK, Json(json!({})))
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
    // `cancel` is idempotent on token mismatch / already-ended window
    // and also restores the chime sink if a chime-active turn ducked
    // it. Both branches of `/listening/start` (chime-active and
    // playback-duck) are released through this one call.
    state.conversation.cancel(&state, token).await;
    (StatusCode::OK, Json(json!({})))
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
    state.conversation.complete(state, None).await;
    response
}
