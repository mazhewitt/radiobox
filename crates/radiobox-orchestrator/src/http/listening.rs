use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::resolve;
use crate::server::ServerState;
use crate::spotify::Provider;
use crate::tts::TtsDiagnostic;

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
        // Hold the fire queue for the listen window: on the pw-play
        // backend this duck ENDS the ring, and the queued ring (or the
        // announcement) must not start under the user's command. Released
        // when the listen resolves (`Conversation::complete` / `cancel`).
        state.chime.hold_for_listen();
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
    //
    // Two sources: Spotify is also paused whenever librespot last reported
    // `playing` (it can play under a BBC provider), and the window records
    // what it paused so its end resumes exactly that. That extra pause needs
    // a resume owed (`ListenDucked`): after a user stop, or an auto-resume
    // that gave up on a dead session (intent `Idle`), it would only leave
    // Spotify paused, or poke a session that is gone.
    let provider = state.playback.current_provider().await;
    let owes_resume = matches!(
        state.conversation.intent().await,
        crate::conversation::PlaybackIntent::ListenDucked { .. }
    );
    let sources = crate::conversation::PausedSources {
        bbc: provider == Provider::Bbc,
        spotify: provider == Provider::Spotify
            || (owes_resume && state.spotify_client.activity.is_playing()),
    };
    state.conversation.note_wake_pauses(token, sources).await;
    if !sources.bbc {
        let paused = pause_spotify_for_capture(&state).await;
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

    // Both pauses at once, so the Spotify round trip adds no capture delay
    // beyond the resolver's own.
    let spotify_pause = async {
        if sources.spotify {
            Some(pause_spotify_for_capture(&state).await)
        } else {
            None
        }
    };
    let (envelope, spotify_paused) =
        tokio::join!(resolve::pause(state.config.as_ref()), spotify_pause);
    let envelope = envelope.map_err(|err| map_resolve_error("listening_start", err))?;
    let paused = envelope.state == "paused" || spotify_paused == Some(true);
    let mut body = json!({
        "paused": paused,
        "state": envelope.state,
        "title": envelope.title,
        "listen_token": token,
        "epoch": epoch,
    });
    if let Some(spotify_paused) = spotify_paused {
        body["spotify_paused"] = json!(spotify_paused);
    }
    Ok(ok(Some("listening_start"), body))
}

/// The wake pause for Spotify, aimed at the Radiobox device when a play
/// through this orchestrator told us its id, so a session moved to a phone
/// is not paused. A failure is logged; capture still runs.
async fn pause_spotify_for_capture(state: &Arc<ServerState>) -> bool {
    match state.spotify_client.pause_played_device().await {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(
                target: "spotify",
                error = ?err,
                "listening_start: spotify pause failed; capture proceeds with music at full volume"
            );
            false
        }
    }
}

/// End-of-listen resume of exactly the sources the window's wake paused,
/// concurrently. Failures are logged, as in [`attempt_implicit_unpause`].
pub async fn resume_paused_sources(
    state: &Arc<ServerState>,
    paused: crate::conversation::PausedSources,
) {
    let spotify = async {
        if paused.spotify {
            if let Err(err) = state.spotify_client.resume().await {
                tracing::warn!(
                    target: "spotify",
                    error = %err,
                    "implicit unpause (spotify) failed; audio may remain paused"
                );
            }
        }
    };
    let bbc = async {
        if paused.bbc {
            if let Err(err) = resolve::unpause(state.config.as_ref()).await {
                tracing::warn!(error = %err, "implicit unpause failed; audio may remain paused");
            }
        }
    };
    tokio::join!(spotify, bbc);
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
/// audio now. `paused`/`stopped` never change intent or provider (that would
/// break the end-of-listen resume); they are only recorded for the
/// post-driftwatch auto-resume guard, which tells the orchestrator's own
/// pauses from user pauses. `restarted` (from the host driftwatch) starts that
/// auto-resume in the background and returns at once. `keys_refused` (also from
/// the driftwatch) is announced in the kitchen, likewise in the background.
pub(super) async fn post_spotify_event(
    State(state): State<Arc<ServerState>>,
    payload: Option<Json<SpotifyEventRequest>>,
) -> impl IntoResponse {
    let event = payload
        .and_then(|Json(body)| body.event)
        .unwrap_or_default();
    let now = std::time::Instant::now();
    // Log the event name so an incident (e.g. a silent `paused` restore after an
    // auto-resume) doesn't depend on inferring it from response latency — the
    // 2026-11-04 false-`ok` in librespot-connect-session-drift/02. Prod runs at
    // RUST_LOG=info, so INFO is the level that reaches Loki.
    tracing::info!(target: "spotify", event = %event, "librespot player event");
    state.spotify_client.activity.note_event(&event, now);
    if event == "restarted" {
        let state = state.clone();
        tokio::spawn(async move {
            crate::spotify::autoresume::run_autoresume(&state, now).await;
        });
    }
    if event == "keys_refused" {
        // Detached: it may wait out a listen window, and logs its own outcome.
        let state = state.clone();
        tokio::spawn(async move {
            crate::spotify::refusal::announce_refusal(&state).await;
        });
    }
    if event == "playing" {
        state.playback.switch_provider(Provider::Spotify).await;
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
    let provider = state.playback.current_provider().await;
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
    listen_token: Option<crate::conversation::ListenToken>,
) -> Response {
    let response = voice_error_response_with_policy(
        state,
        error,
        confirmation_tts,
        existing_error_tts,
        should_speak_error_tts,
    )
    .await;
    // The turn's own token: the spoken error above takes seconds, and a wake
    // during it opens a newer window this ending must leave alone.
    state.conversation.complete(state, listen_token).await;
    response
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use axum::extract::State;
    use axum::response::IntoResponse;

    use super::post_listening_start;
    use crate::config::Config;
    use crate::server::ServerState;
    use crate::spotify::Provider;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    // spec: spotify-degraded-stop/background-ducking-pause-does-not-force-stop
    #[tokio::test]
    async fn degraded_ducking_pause_fails_best_effort_and_does_not_force_stop() {
        let dir = tempfile::TempDir::new().unwrap();
        let sentinel = dir.path().join("reclaim/forcestop.request");
        let cfg = Config {
            dry_run: false,
            spotify_token_path: dir.path().join("no-token.json"),
            forcestop_enabled: true,
            forcestop_sentinel_path: sentinel.clone(),
            forcestop_cooldown_ms: 30_000,
            ..Config::test_default()
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("sole Arc"));
        inner.playback.seed_provider_for_test(Provider::Spotify);
        let state = Arc::new(inner);
        // GIVEN the Spotify client is Degraded and force-stop is enabled.
        assert!(state.spotify_client.is_degraded().await.is_some());
        assert!(state.forcestop.enabled());

        let buf = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(buf.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish();
        // WHEN a wake fires and the ducking pause is issued.
        let resp = {
            let _guard = tracing::subscriber::set_default(subscriber);
            post_listening_start(State(state.clone()))
                .await
                .expect("listening/start must not fail on a pause failure")
                .into_response()
        };

        // THEN the pause fails best-effort (paused:false, capture proceeds)...
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["result"]["paused"], false, "{v}");
        assert_eq!(v["result"]["source"], "spotify", "{v}");
        // ...and is logged.
        let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(
            logs.contains("spotify pause failed"),
            "ducking pause failure must be logged: {logs}"
        );
        // AND no force-stop is signalled.
        assert!(!sentinel.exists(), "ducking pause must not write the sentinel");
        assert!(state.forcestop.last_signal_wall().await.is_none());
    }
}
