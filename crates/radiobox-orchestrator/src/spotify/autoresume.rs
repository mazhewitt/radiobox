//! Resume in-progress Spotify playback after an autonomous driftwatch
//! restart of librespot (`spotify-autoresume-after-driftwatch-restart`).
//!
//! The host driftwatch restarts a drifted `radiobox-librespot` on its own and
//! then POSTs `{"event":"restarted","cause":"driftwatch"}` to `/spotify/event`.
//! The restart brings the device back but not the music; this module decides
//! whether the household was still listening and, if so, transfers playback
//! back to `Radiobox` with `play:true` (Spotify's server state carries the
//! context and position).
//!
//! The guard needs to tell the orchestrator's OWN pauses (the wake-window
//! duck, voice pause/stop) from a user pause in the phone app. Every call to
//! [`SpotifyClient::pause`](super::SpotifyClient::pause) stamps
//! [`PlayerActivity::note_own_pause`]; a librespot `paused`/`stopped` event
//! outside [`OWN_PAUSE_CORRELATION`] of that stamp is a user pause.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::conversation::PlaybackIntent;
use crate::server::ServerState;

use super::{DeviceInfo, Provider};

/// How long after the orchestrator's own `pause()` a librespot
/// `paused`/`stopped` event is attributed to that pause. librespot's event
/// after a Web API pause typically lands within ~1–2 s; 5 s gives 2.5x
/// headroom. Misattributing an app pause inside the window is harmless: the
/// music was already paused by the orchestrator, so the app pause changed
/// nothing audible.
pub const OWN_PAUSE_CORRELATION: Duration = Duration::from_secs(5);

/// Playback that left `playing` at most this long before the restart signal
/// still counts as "still listening" (decided 2026-09-23).
pub const LEFT_PLAYING_GRACE: Duration = Duration::from_secs(120);

/// Upper bound on deferring a resume while a voice turn holds the listen
/// window open. Past it the resume is skipped rather than fighting the turn.
pub const LISTEN_WINDOW_DEFER_MAX: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
struct Activity {
    own_pause_at: Option<Instant>,
    left_playing_at: Option<Instant>,
    user_paused: bool,
}

/// Own-pause and librespot player-event bookkeeping. Times are passed in so
/// tests can place events minutes in the past without sleeping.
#[derive(Debug, Default)]
pub struct PlayerActivity(Mutex<Activity>);

impl PlayerActivity {
    /// The orchestrator is issuing (or just issued) a Spotify pause itself.
    pub fn note_own_pause(&self, now: Instant) {
        self.0.lock().unwrap().own_pause_at = Some(now);
    }

    /// A librespot `--onevent` player event. `paused`/`stopped` stamp the
    /// left-playing time and, when not caused by an own pause, mark a user
    /// pause; `playing` clears both. Other events are ignored.
    pub fn note_event(&self, event: &str, now: Instant) {
        let mut a = self.0.lock().unwrap();
        match event {
            "paused" | "stopped" => {
                a.left_playing_at = Some(now);
                let own = a
                    .own_pause_at
                    .is_some_and(|t| now.saturating_duration_since(t) <= OWN_PAUSE_CORRELATION);
                if !own {
                    a.user_paused = true;
                }
            }
            "playing" => {
                a.left_playing_at = None;
                a.user_paused = false;
            }
            _ => {}
        }
    }

    /// A voice pause/stop whose Web API call FAILED (e.g. 404 against a
    /// drifted or restarting librespot). The intent is only moved to
    /// `UserStopped` on a successful stop, so without this the resume would
    /// bring back music the user asked to stop. Cleared by `playing`.
    pub fn note_failed_voice_pause(&self) {
        self.0.lock().unwrap().user_paused = true;
    }

    /// Why a resume at `signal_at` is not allowed by the player events, if
    /// it is not.
    fn blocked(&self, signal_at: Instant) -> Option<&'static str> {
        let a = self.0.lock().unwrap();
        if a.user_paused {
            return Some("user_paused");
        }
        match a.left_playing_at {
            Some(t) if signal_at.saturating_duration_since(t) > LEFT_PLAYING_GRACE => {
                Some("left_playing_too_long_ago")
            }
            _ => None,
        }
    }
}

/// Result of one auto-resume attempt; `marker()` is the logged
/// `spotify.autoresume` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoresumeOutcome {
    Ok,
    SkippedGuard(&'static str),
    DeviceTimeout,
    TransferFailed,
}

impl AutoresumeOutcome {
    pub fn marker(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::SkippedGuard(_) => "skipped_guard",
            Self::DeviceTimeout => "device_timeout",
            Self::TransferFailed => "transfer_failed",
        }
    }
}

/// `Ok(intent)` when a resume is allowed, carrying the intent it was judged
/// on (the give-up compare-and-sets against it); `Err(reason)` otherwise.
async fn guard(
    state: &Arc<ServerState>,
    signal_at: Instant,
) -> Result<PlaybackIntent, &'static str> {
    if state.playback.current_provider().await != Provider::Spotify {
        return Err("provider_not_spotify");
    }
    let intent = state.conversation.intent().await;
    match intent {
        PlaybackIntent::Playing | PlaybackIntent::ListenDucked { .. } => {}
        PlaybackIntent::UserStopped => return Err("user_stopped"),
        PlaybackIntent::Idle => return Err("idle"),
    }
    match state.spotify_client.activity.blocked(signal_at) {
        Some(reason) => Err(reason),
        None => Ok(intent),
    }
}

/// A voice turn owns the listen window: poll until it closes, at most
/// [`LISTEN_WINDOW_DEFER_MAX`]. `Err` when it is still open past that.
async fn defer_for_listen_window(state: &Arc<ServerState>) -> Result<(), &'static str> {
    let defer_until = Instant::now() + LISTEN_WINDOW_DEFER_MAX;
    let poll = Duration::from_millis(state.config.reclaim_poll_interval_ms);
    while state.conversation.current().await.is_some() {
        if Instant::now() >= defer_until {
            return Err("listen_window_open");
        }
        tokio::time::sleep(poll).await;
    }
    Ok(())
}

/// Poll the device list for `Radiobox` with the reclaim poll budget. The
/// driftwatch signals only after `systemctl restart` returned, so presence
/// alone is enough (no completion stamp is needed here).
async fn wait_for_device(state: &Arc<ServerState>) -> Option<DeviceInfo> {
    let cfg = &state.config;
    let deadline = Instant::now() + Duration::from_millis(cfg.reclaim_timeout_ms);
    let poll = Duration::from_millis(cfg.reclaim_poll_interval_ms);
    let client = &state.spotify_client;
    loop {
        if let Ok(Some(device)) = client.lookup_device_by_name(&client.device_name).await {
            return Some(device);
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(poll).await;
    }
}

/// Handle a `restarted` signal received at `signal_at`. Defers while a
/// listen window is open, applies the guard, waits for the device, then
/// transfers with `play:true`. On device timeout or transfer failure the
/// playback state is cleared to stopped (compare-and-set: only if nothing
/// changed it since the guard) with one WARN. Every outcome is logged with a
/// `spotify.autoresume` marker.
pub async fn run_autoresume(state: &Arc<ServerState>, signal_at: Instant) -> AutoresumeOutcome {
    let (outcome, judged) = attempt(state, signal_at).await;
    match outcome {
        AutoresumeOutcome::Ok => tracing::info!(
            spotify.autoresume = outcome.marker(),
            "resumed Spotify on Radiobox after driftwatch restart"
        ),
        AutoresumeOutcome::SkippedGuard(reason) => tracing::info!(
            spotify.autoresume = outcome.marker(),
            reason,
            "not resuming Spotify after driftwatch restart"
        ),
        AutoresumeOutcome::DeviceTimeout | AutoresumeOutcome::TransferFailed => {
            let cleared = match judged {
                Some(intent) => state.conversation.note_playback_lost(state, intent).await,
                None => false,
            };
            if cleared {
                tracing::warn!(
                    spotify.autoresume = outcome.marker(),
                    "could not resume Spotify after driftwatch restart; playback state cleared to stopped"
                );
            } else {
                tracing::warn!(
                    spotify.autoresume = outcome.marker(),
                    "could not resume Spotify after driftwatch restart; playback state changed meanwhile, left alone"
                );
            }
        }
    }
    outcome
}

/// The outcome, plus the intent the last passing guard judged (the value a
/// give-up compare-and-sets against).
async fn attempt(
    state: &Arc<ServerState>,
    signal_at: Instant,
) -> (AutoresumeOutcome, Option<PlaybackIntent>) {
    // A voice turn owns the listen window: let it finish, then judge the
    // state it left (a stop or a BBC play in the turn skips the resume).
    if let Err(reason) = defer_for_listen_window(state).await {
        return (AutoresumeOutcome::SkippedGuard(reason), None);
    }
    let judged = match guard(state, signal_at).await {
        Ok(intent) => intent,
        Err(reason) => return (AutoresumeOutcome::SkippedGuard(reason), None),
    };
    let Some(device) = wait_for_device(state).await else {
        return (AutoresumeOutcome::DeviceTimeout, Some(judged));
    };
    // Re-check: a wake may have opened a window, or the user may have acted,
    // while the device was coming back. The window owns the turn again.
    if let Err(reason) = defer_for_listen_window(state).await {
        return (AutoresumeOutcome::SkippedGuard(reason), None);
    }
    let judged = match guard(state, signal_at).await {
        Ok(intent) => intent,
        Err(reason) => return (AutoresumeOutcome::SkippedGuard(reason), None),
    };
    match state.spotify_client.transfer_and_play(&device).await {
        Ok(()) => (AutoresumeOutcome::Ok, None),
        Err(err) => {
            tracing::debug!(target: "spotify", error = %err, "autoresume transfer failed");
            (AutoresumeOutcome::TransferFailed, Some(judged))
        }
    }
}

#[cfg(test)]
#[path = "autoresume_tests.rs"]
mod tests;
