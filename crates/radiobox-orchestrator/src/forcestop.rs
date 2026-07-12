//! Orchestrator-driven force-stop of the kitchen Spotify Connect speaker when
//! the Spotify Web API client is `Degraded`.
//!
//! Field-observed failure (see `stop-speaker-when-spotify-degraded` design):
//! when the orchestrator's Spotify refresh token is revoked, `SpotifyClient`
//! enters its `Degraded` state and every Web API call — including the
//! `PUT /v1/me/player/pause` behind a voice "stop" — fails before leaving the
//! box. librespot (the Connect receiver) keeps playing the loaded context
//! autonomously, so the speaker is "stuck on" with no voice recourse. The
//! documented manual fix is `systemctl restart radiobox-librespot`, which drops
//! the Connect session and stops playback while leaving the device registered.
//!
//! The orchestrator runs unprivileged inside its own container and cannot
//! restart a host systemd unit, so it is **privilege-separated**: this client
//! only drops a sentinel file into a host-bind-mounted directory; a host-side
//! `radiobox-librespot-forcestop.path` unit watches it and runs a oneshot that
//! performs `systemctl restart radiobox-librespot` and consumes the sentinel.
//!
//! This mirrors [`crate::reclaim`] but for a distinct purpose and with a
//! distinct, **restart-only** oneshot (no credential restore — a degraded
//! *token* does not corrupt librespot's cache, unlike a device *takeover*).
//! It is also simpler: unlike reclaim it does not poll for the device to
//! re-register, because the goal is only to halt playback, not to recover
//! control (which needs a re-mint).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::Mutex;

/// Minimum spacing between host-trigger signals from the orchestrator side, so
/// a user mashing "stop" cannot storm the librespot restart. The host oneshot
/// has its own cooldown backstop; this keeps the orchestrator from rewriting
/// the sentinel on every utterance. Matches reclaim's default shape.
pub const DEFAULT_FORCESTOP_COOLDOWN: Duration = Duration::from_secs(30);

/// Configuration for [`ForceStopClient`], derived from `Config` at boot.
#[derive(Debug, Clone)]
pub struct ForceStopConfig {
    /// Master kill-switch. When false, [`ForceStopClient::signal`] is a no-op
    /// that returns [`SignalOutcome::Disabled`] without writing — the degraded
    /// stop then falls through to the existing spoken authorisation error.
    pub enabled: bool,
    /// Sentinel file the orchestrator writes to ask the host trigger to run.
    /// Lives in a directory bind-mounted into the orchestrator container and
    /// watched by `radiobox-librespot-forcestop.path` on the host. Defaults to
    /// the shared reclaim directory with a distinct filename so no second bind
    /// mount is needed.
    pub sentinel_path: PathBuf,
    /// Minimum spacing between sentinel writes from this client.
    pub cooldown: Duration,
}

impl ForceStopConfig {
    /// Disabled config with placeholder values — for tests / contexts that
    /// never force-stop.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            sentinel_path: PathBuf::from("/var/lib/radiobox/reclaim/forcestop.request"),
            cooldown: DEFAULT_FORCESTOP_COOLDOWN,
        }
    }
}

/// Outcome of a single [`ForceStopClient::signal`] attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalOutcome {
    /// The sentinel was (re)written; the host trigger will fire.
    Signalled,
    /// Within the cooldown window — the sentinel was not rewritten. A prior
    /// signal is assumed to be driving (or to have just driven) the host
    /// restart, so the speaker is already being stopped.
    Cooldown,
    /// The kill-switch is off; nothing was written.
    Disabled,
}

impl SignalOutcome {
    /// Whether the speaker is being (or has just been) stopped as a result of
    /// this or a recent signal — i.e. a spoken confirmation is warranted.
    /// `Disabled` is not a stop.
    pub fn stopping(self) -> bool {
        matches!(self, SignalOutcome::Signalled | SignalOutcome::Cooldown)
    }
}

/// Orchestrator side of the force-stop mechanism. Cheap to construct; holds
/// only the config and the last-signal timestamp for cooldown bookkeeping.
pub struct ForceStopClient {
    config: ForceStopConfig,
    /// Monotonic time (cooldown arithmetic) + wall time (restart-completion
    /// stamp comparison in the drift-recovery path) of the last sentinel write.
    last_signal: Mutex<Option<(Instant, SystemTime)>>,
}

impl ForceStopClient {
    pub fn new(config: ForceStopConfig) -> Self {
        Self {
            config,
            last_signal: Mutex::new(None),
        }
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    /// Drop the sentinel file to ask the host trigger to restart librespot and
    /// thereby drop the autonomous Connect session. Cooldown-guarded: returns
    /// [`SignalOutcome::Cooldown`] (without writing) if signalled within
    /// `cooldown`, and [`SignalOutcome::Disabled`] (without writing) when the
    /// kill-switch is off. Errors only on I/O failure writing the sentinel.
    pub async fn signal(&self) -> std::io::Result<SignalOutcome> {
        if !self.config.enabled {
            return Ok(SignalOutcome::Disabled);
        }
        let mut last = self.last_signal.lock().await;
        if let Some((t, _)) = *last {
            if t.elapsed() < self.config.cooldown {
                return Ok(SignalOutcome::Cooldown);
            }
        }
        // Record the wall time BEFORE writing the sentinel so the host
        // restart-completion stamp always compares strictly later.
        let wall = SystemTime::now();
        write_sentinel(&self.config.sentinel_path)?;
        *last = Some((Instant::now(), wall));
        Ok(SignalOutcome::Signalled)
    }

    /// Wall time of the last sentinel write, for anchoring a
    /// restart-completion wait when [`Self::signal`] returned
    /// [`SignalOutcome::Cooldown`] (the prior signal's restart is the one
    /// being waited on). `None` if this client has never signalled.
    pub async fn last_signal_wall(&self) -> Option<SystemTime> {
        self.last_signal.lock().await.map(|(_, wall)| wall)
    }
}

/// Write/create the sentinel file. The host `radiobox-librespot-forcestop.path`
/// unit watches it with `PathExists` (level-triggered on presence) and the
/// oneshot deletes it when it finishes, so re-creating the file after a prior
/// force-stop re-fires the trigger. `File::create` truncates-or-creates; the
/// payload is a unix timestamp purely for human inspection — existence is the
/// actual signal. Not a secret — mode is the process default.
fn write_sentinel(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut f = std::fs::File::create(path)?;
    writeln!(f, "{now}")?;
    f.sync_all()?;
    Ok(())
}

impl ForceStopClient {
    /// Test/diagnostic accessor for the configured sentinel path.
    #[cfg(test)]
    fn sentinel_path(&self) -> &Path {
        &self.config.sentinel_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn cfg(dir: &TempDir) -> ForceStopConfig {
        ForceStopConfig {
            enabled: true,
            sentinel_path: dir.path().join("reclaim/forcestop.request"),
            cooldown: Duration::from_millis(50),
        }
    }

    #[tokio::test]
    async fn signal_writes_sentinel_then_cooldown_suppresses_rewrite() {
        let dir = TempDir::new().unwrap();
        let client = ForceStopClient::new(cfg(&dir));
        let path = client.sentinel_path().to_path_buf();

        assert_eq!(client.signal().await.unwrap(), SignalOutcome::Signalled);
        assert!(path.exists(), "sentinel must be written on first signal");

        // Immediately again → within cooldown → not rewritten, but still a stop.
        let again = client.signal().await.unwrap();
        assert_eq!(again, SignalOutcome::Cooldown);
        assert!(
            again.stopping(),
            "cooldown still means the speaker is stopping"
        );

        // After the cooldown elapses, a fresh signal is allowed again.
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(client.signal().await.unwrap(), SignalOutcome::Signalled);
    }

    #[tokio::test]
    async fn disabled_force_stop_is_a_noop_and_does_not_signal() {
        let dir = TempDir::new().unwrap();
        let mut config = cfg(&dir);
        config.enabled = false;
        let client = ForceStopClient::new(config);

        let outcome = client.signal().await.unwrap();
        assert_eq!(outcome, SignalOutcome::Disabled);
        assert!(!outcome.stopping(), "disabled is not a stop");
        assert!(
            !client.sentinel_path().exists(),
            "disabled force-stop must not write the sentinel"
        );
    }
}
