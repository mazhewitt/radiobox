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
    /// Last time a librespot `playing` event arrived (set on every `playing`).
    /// The auto-resume confirm wait reads it to confirm playback (re)started
    /// after a transfer — a 2xx/403 transfer only means Spotify *accepted* it.
    last_playing_at: Option<Instant>,
    /// Number of auto-resume confirm waits in progress (a count, not a flag, so
    /// overlapping attempts cannot end each other's window). While non-zero, a
    /// `paused`/`stopped` is the resume's own echo, not a user pause (which
    /// would otherwise block the retry). See `librespot-connect-session-drift/02`.
    confirming: u32,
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
    /// left-playing time and, when not caused by an own pause and not inside an
    /// auto-resume confirm window, mark a user pause; `playing` records the
    /// confirmation time and clears both. Other events are ignored.
    pub fn note_event(&self, event: &str, now: Instant) {
        let mut a = self.0.lock().unwrap();
        match event {
            "paused" | "stopped" => {
                a.left_playing_at = Some(now);
                // Inside a confirm window a `paused`/`stopped` is the resume's
                // own echo (the transfer's `play:true` did not land, or the
                // device is paused) — not a user pause, so it must not set
                // `user_paused` (which would block a later resume).
                if a.confirming == 0 {
                    let own = a
                        .own_pause_at
                        .is_some_and(|t| now.saturating_duration_since(t) <= OWN_PAUSE_CORRELATION);
                    if !own {
                        a.user_paused = true;
                    }
                }
            }
            "playing" => {
                a.last_playing_at = Some(now);
                a.left_playing_at = None;
                a.user_paused = false;
            }
            _ => {}
        }
    }

    /// Open an auto-resume confirm window: until the returned guard drops, a
    /// `paused`/`stopped` player event is treated as the resume's own echo, not
    /// a user pause. Drop-based, so a cancelled attempt cannot leave it open.
    pub fn confirmation(&self) -> ConfirmationGuard<'_> {
        self.0.lock().unwrap().confirming += 1;
        ConfirmationGuard(self)
    }

    /// Whether a librespot `playing` event arrived at or after `at` — i.e.
    /// playback is confirmed to have (re)started since the resume transferred.
    pub fn playing_since(&self, at: Instant) -> bool {
        self.0
            .lock()
            .unwrap()
            .last_playing_at
            .is_some_and(|t| t >= at)
    }

    /// Whether librespot's last player event was `playing` (a `playing` has
    /// arrived and no `paused`/`stopped` since).
    pub fn is_playing(&self) -> bool {
        let a = self.0.lock().unwrap();
        a.last_playing_at.is_some() && a.left_playing_at.is_none()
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

/// An open auto-resume confirm window; see [`PlayerActivity::confirmation`].
pub struct ConfirmationGuard<'a>(&'a PlayerActivity);

impl Drop for ConfirmationGuard<'_> {
    fn drop(&mut self) {
        let mut a = self.0 .0.lock().unwrap();
        a.confirming = a.confirming.saturating_sub(1);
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
    /// The transfer was accepted (2xx or a benign 403) and one resume retry was
    /// issued, but no librespot `playing` event arrived after either — playback did not
    /// actually start (the 2026-11-04 silent `paused` restore, logged `ok`
    /// before this). State is cleared like a device timeout.
    NotPlaying,
}

impl AutoresumeOutcome {
    pub fn marker(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::SkippedGuard(_) => "skipped_guard",
            Self::DeviceTimeout => "device_timeout",
            Self::TransferFailed => "transfer_failed",
            Self::NotPlaying => "not_playing",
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
pub(super) async fn defer_for_listen_window(state: &Arc<ServerState>) -> Result<(), &'static str> {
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
/// transfers with `play:true` and confirms a librespot `playing` (one resume
/// retry if it does not come). On device timeout, transfer failure or
/// `not_playing` the playback state is cleared to stopped (compare-and-set: only if nothing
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
        AutoresumeOutcome::DeviceTimeout
        | AutoresumeOutcome::TransferFailed
        | AutoresumeOutcome::NotPlaying => {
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
    // Transfer back with play:true. A 2xx (or a benign 403) only means Spotify
    // *accepted* the transfer; playback is confirmed by the `playing` event the
    // device emits — that silent `paused` restore was the 2026-11-04 false-`ok`.
    //
    // The confirm baseline and the echo window open BEFORE the transfer: a
    // `playing` (or a `paused` echo) can land while the PUT's response is still
    // in flight.
    let activity = &state.spotify_client.activity;
    let since = Instant::now();
    let mut echo_window = Some(activity.confirmation());
    if let Err(err) = state.spotify_client.transfer_and_play(&device).await {
        // INFO, not DEBUG: prod runs at RUST_LOG=info and the status is the
        // diagnostic (the give-up WARN below carries only the marker). Not WARN,
        // so a give-up stays exactly one WARN.
        tracing::info!(target: "spotify", error = %err, "autoresume transfer failed");
        return (AutoresumeOutcome::TransferFailed, Some(judged));
    }
    let mut judged = judged;
    let mut retried = false;
    loop {
        match confirm_playback(state, since).await {
            Confirm::Playing => return (AutoresumeOutcome::Ok, None),
            Confirm::ListenWindow => {
                // A wake owns the turn: its duck/unduck and anything the user
                // does in it are not the resume's echo. Let it finish, judge the
                // state it left, then confirm afresh — an unduck's `playing`
                // counts as confirmation.
                echo_window.take();
                if let Err(reason) = defer_for_listen_window(state).await {
                    return (AutoresumeOutcome::SkippedGuard(reason), None);
                }
                judged = match guard(state, signal_at).await {
                    Ok(intent) => intent,
                    Err(reason) => return (AutoresumeOutcome::SkippedGuard(reason), None),
                };
                echo_window.get_or_insert_with(|| activity.confirmation());
            }
            Confirm::TimedOut if retried => return (AutoresumeOutcome::NotPlaying, Some(judged)),
            Confirm::TimedOut => {
                // Re-judge before acting again (a `paused` echo inside the
                // window is not a user pause, so it does not block this).
                judged = match guard(state, signal_at).await {
                    Ok(intent) => intent,
                    Err(reason) => return (AutoresumeOutcome::SkippedGuard(reason), None),
                };
                // A wake that opened after the confirm poll's last look owns the
                // turn: never retry into it. Go round again; the next confirm
                // pass sees the window and defers.
                if state.conversation.current().await.is_some() {
                    continue;
                }
                // One resume retry: a body-less play on the device keeps
                // Spotify's context and position. It stamps no own-pause. Its
                // HTTP result does not decide the outcome (a 403 can mean
                // "already playing"); the `playing` event does.
                retried = true;
                match state.spotify_client.resume_on_device(&device).await {
                    Ok(()) => tracing::info!(target: "spotify", "autoresume resume retry accepted"),
                    Err(err) => tracing::info!(
                        target: "spotify",
                        error = %err,
                        "autoresume resume retry rejected; still waiting for playing"
                    ),
                }
            }
        }
    }
}

enum Confirm {
    Playing,
    ListenWindow,
    TimedOut,
}

/// Wait up to `autoresume_confirm_timeout_ms` for a librespot `playing` event
/// at or after `since` (taken before the transfer, so a `playing` that beat the
/// transfer's response counts, and one from before the transfer cannot).
/// Returns early with `ListenWindow` when a wake opens one: the turn owns the
/// device until it closes.
async fn confirm_playback(state: &Arc<ServerState>, since: Instant) -> Confirm {
    let deadline =
        Instant::now() + Duration::from_millis(state.config.autoresume_confirm_timeout_ms);
    let poll = Duration::from_millis(state.config.reclaim_poll_interval_ms);
    loop {
        if state.spotify_client.activity.playing_since(since) {
            return Confirm::Playing;
        }
        if state.conversation.current().await.is_some() {
            return Confirm::ListenWindow;
        }
        if Instant::now() >= deadline {
            return Confirm::TimedOut;
        }
        tokio::time::sleep(poll).await;
    }
}

#[cfg(test)]
#[path = "autoresume_tests.rs"]
mod tests;
