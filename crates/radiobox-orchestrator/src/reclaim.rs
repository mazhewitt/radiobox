//! Orchestrator-driven reclaim of the kitchen Spotify Connect device.
//!
//! Field-observed failure (see `reclaim-kitchen-spotify-speaker` design): a
//! family member selecting `Radiobox` from their phone's Spotify device picker
//! performs a zeroconf `addUser` handshake; librespot rebinds to **their**
//! account and overwrites its cached `credentials.json`, evicting the kitchen
//! account. `Radiobox` then disappears from the kitchen account's
//! `/v1/me/player/devices` and the orchestrator gets `DeviceNotFound`.
//!
//! Reclaim re-authenticates librespot as the kitchen account by restoring a
//! known-good kitchen credential blob into librespot's cache and restarting the
//! librespot unit. The orchestrator runs unprivileged inside its own container
//! and cannot restart a host systemd unit or write the host-owned cache volume
//! directly, so it is **privilege-separated**: this client only drops a sentinel
//! file into a shared location; a host-side `radiobox-librespot-reclaim.path`
//! unit watches it and runs a oneshot that performs the credential restore +
//! `systemctl restart radiobox-librespot`.
//!
//! This module owns only the orchestrator side: writing the sentinel
//! (cooldown-guarded so an auto-reclaim loop can't storm the host trigger) and
//! polling for the device to re-register within a bounded timeout. The poll is
//! generic over a probe closure so the timeout logic is unit-testable without a
//! live `SpotifyClient`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::Mutex;
use tracing::{info, warn};

/// Poll budget while waiting for `Radiobox` to re-register after a reclaim
/// restart. Measured on the Pi (tasks.md 1.3): sentinel-drop → librespot
/// re-authenticated ≈ 11s (dominated by the `systemctl restart` stop/start
/// cycle), with the Web API device-list entry appearing a beat later — so 20s
/// gives comfortable margin. Tune via `RADIOBOX_RECLAIM_TIMEOUT_MS`.
pub const DEFAULT_RECLAIM_TIMEOUT: Duration = Duration::from_secs(20);
/// Spacing between device-presence probes during the reclaim wait.
pub const DEFAULT_RECLAIM_POLL_INTERVAL: Duration = Duration::from_millis(750);
/// Minimum spacing between host-trigger signals from the orchestrator side.
/// The host oneshot has its own cooldown backstop; this keeps the orchestrator
/// from rewriting the sentinel on every retry.
pub const DEFAULT_RECLAIM_COOLDOWN: Duration = Duration::from_secs(30);

/// Configuration for [`ReclaimClient`], derived from `Config` at boot.
#[derive(Debug, Clone)]
pub struct ReclaimConfig {
    /// Master kill-switch. When false, [`ReclaimClient::reclaim_for`] is a
    /// no-op that returns `None` without signalling — auto-reclaim and the
    /// voice command then fall through to the existing spoken offline error.
    pub enabled: bool,
    /// Sentinel file the orchestrator writes to ask the host trigger to run.
    /// Lives in a directory bind-mounted into the orchestrator container and
    /// watched by `radiobox-librespot-reclaim.path` on the host.
    pub sentinel_path: PathBuf,
    /// Completion stamp the host trigger oneshots (reclaim AND force-stop)
    /// touch after their `systemctl restart radiobox-librespot` returns. The
    /// probe only accepts a re-registered device once this stamp postdates the
    /// signal, so the dying pre-restart librespot re-registering mid-shutdown
    /// cannot satisfy the poll (librespot-drift-auto-recovery D2). Shares the
    /// sentinel directory, so no extra bind mount is needed.
    pub stamp_path: PathBuf,
    /// Upper bound on the device-reappear wait after signalling.
    pub timeout: Duration,
    /// Spacing between device-presence probes during the wait.
    pub poll_interval: Duration,
    /// Minimum spacing between sentinel writes from this client.
    pub cooldown: Duration,
}

impl ReclaimConfig {
    /// Disabled config with placeholder values — for tests / contexts that
    /// never reclaim.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            sentinel_path: PathBuf::from("/var/lib/radiobox/reclaim/reclaim.request"),
            stamp_path: PathBuf::from("/var/lib/radiobox/reclaim/librespot-restart.stamp"),
            timeout: DEFAULT_RECLAIM_TIMEOUT,
            poll_interval: DEFAULT_RECLAIM_POLL_INTERVAL,
            cooldown: DEFAULT_RECLAIM_COOLDOWN,
        }
    }
}

/// Outcome of a single [`ReclaimClient::signal`] attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalOutcome {
    /// The sentinel was (re)written; the host trigger will fire.
    Signalled,
    /// Within the cooldown window — the sentinel was not rewritten. A prior
    /// signal is assumed to be driving (or to have just driven) the host
    /// restart, so the caller should still poll for the device.
    Cooldown,
}

/// Orchestrator side of the reclaim mechanism. Cheap to construct; holds only
/// the config and the last-signal timestamps for cooldown/stamp bookkeeping.
pub struct ReclaimClient {
    config: ReclaimConfig,
    /// Monotonic time (cooldown arithmetic) + wall time (stamp-mtime
    /// comparison) of the last sentinel write.
    last_signal: Mutex<Option<(Instant, SystemTime)>>,
}

/// A bounded wait for the host librespot restart driven by one signal:
/// carries the recovery's deadline, the signal's wall time (which the host
/// completion stamp must postdate), and the polling parameters. Re-entrant —
/// after a transfer 500 on the retried play the caller can `wait_for` again
/// on the same window (librespot-drift-auto-recovery D3).
pub struct RestartWait {
    deadline: Instant,
    signal_wall: SystemTime,
    stamp_path: PathBuf,
    poll_interval: Duration,
}

impl RestartWait {
    /// Poll `probe` until the host restart has completed (completion stamp
    /// mtime postdates the signal) AND `probe` yields a value, or the window's
    /// deadline passes. Presence alone is deliberately not enough: the dying
    /// pre-restart librespot can re-register mid-shutdown (the 2026-07-11
    /// zombie race), so the probe result is ignored until the stamp proves the
    /// restart finished.
    pub async fn wait_for<T, F, Fut>(&self, mut probe: F) -> Option<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Option<T>>,
    {
        loop {
            if stamp_postdates(&self.stamp_path, self.signal_wall) {
                if let Some(value) = probe().await {
                    info!(target: "reclaim", "Radiobox re-registered after host restart completed");
                    return Some(value);
                }
            }
            if Instant::now() >= self.deadline {
                warn!(
                    target: "reclaim",
                    "librespot restart did not complete (stamp + device) within the recovery window"
                );
                return None;
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }
}

impl ReclaimClient {
    pub fn new(config: ReclaimConfig) -> Self {
        Self {
            config,
            last_signal: Mutex::new(None),
        }
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    /// Drop the sentinel file to ask the host trigger to restore the kitchen
    /// credential blob and restart librespot. Cooldown-guarded: returns
    /// [`SignalOutcome::Cooldown`] (without writing) if signalled within
    /// `cooldown`. Errors only on I/O failure writing the sentinel.
    pub async fn signal(&self) -> std::io::Result<SignalOutcome> {
        let mut last = self.last_signal.lock().await;
        if let Some((t, _)) = *last {
            if t.elapsed() < self.config.cooldown {
                return Ok(SignalOutcome::Cooldown);
            }
        }
        // Record the wall time BEFORE writing the sentinel so a stamp written
        // by the resulting restart always compares strictly later.
        let wall = SystemTime::now();
        write_sentinel(&self.config.sentinel_path)?;
        *last = Some((Instant::now(), wall));
        Ok(SignalOutcome::Signalled)
    }

    /// Signal the host reclaim trigger and return the [`RestartWait`] window
    /// for this recovery, or `None` if reclaim is disabled or the sentinel
    /// write fails. On [`SignalOutcome::Cooldown`] the wait is anchored to the
    /// prior signal's wall time — that signal's restart is the one being
    /// waited on.
    pub async fn begin_restart_wait(&self) -> Option<RestartWait> {
        if !self.config.enabled {
            info!(target: "reclaim", "reclaim disabled — skipping");
            return None;
        }
        match self.signal().await {
            Ok(SignalOutcome::Signalled) => {
                info!(target: "reclaim", "signalled host reclaim trigger; waiting for Radiobox")
            }
            Ok(SignalOutcome::Cooldown) => {
                info!(target: "reclaim", "within reclaim cooldown — polling without re-signalling")
            }
            Err(e) => {
                warn!(target: "reclaim", error = %e, "failed to write reclaim sentinel");
                return None;
            }
        }
        let signal_wall = self
            .last_signal
            .lock()
            .await
            .map(|(_, wall)| wall)
            .unwrap_or_else(SystemTime::now);
        Some(self.restart_wait_from(signal_wall))
    }

    /// Build a [`RestartWait`] anchored to `signal_wall` using this client's
    /// window parameters, without signalling the reclaim trigger. Used by the
    /// listed-but-drifted recovery path, whose restart is signalled through
    /// the restart-only force-stop trigger instead (both host oneshots write
    /// the same completion stamp).
    pub fn restart_wait_from(&self, signal_wall: SystemTime) -> RestartWait {
        RestartWait {
            deadline: Instant::now() + self.config.timeout,
            signal_wall,
            stamp_path: self.config.stamp_path.clone(),
            poll_interval: self.config.poll_interval,
        }
    }

    /// Full reclaim: signal the host trigger, then poll `probe` until the
    /// restart completes and it yields a value, or the timeout elapses.
    /// `probe` is the device-presence probe, injected so the timeout logic
    /// stays unit-testable without a live `SpotifyClient`. Returns the probed
    /// value on reappearance, or `None` if reclaim is disabled, the sentinel
    /// write fails, or the restart+device do not complete within the timeout.
    pub async fn reclaim_for<T, F, Fut>(&self, probe: F) -> Option<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Option<T>>,
    {
        self.begin_restart_wait().await?.wait_for(probe).await
    }
}

/// Whether the host completion stamp exists and its mtime is strictly after
/// `since` (the signal wall time, captured before the sentinel write). Strict
/// comparison per spec ("the stamp's timestamp is later than the signal
/// time"): the restart takes ~11s on the Pi, so a legitimate stamp is never
/// equal to the signal time even at coarse mtime granularity — equality can
/// only mean a stale stamp. Missing or unreadable stamp → false: without
/// proof the restart completed, the poll must keep waiting.
fn stamp_postdates(path: &Path, since: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(|mtime| mtime > since)
        .unwrap_or(false)
}

/// Write/create the sentinel file. The host `radiobox-librespot-reclaim.path`
/// unit watches it with `PathExists` (level-triggered on presence) and the
/// oneshot deletes it when it finishes, so re-creating the file after a prior
/// reclaim re-fires the trigger. `File::create` truncates-or-creates; the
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::TempDir;

    fn cfg(dir: &TempDir) -> ReclaimConfig {
        ReclaimConfig {
            enabled: true,
            sentinel_path: dir.path().join("reclaim/reclaim.request"),
            stamp_path: dir.path().join("reclaim/librespot-restart.stamp"),
            // Tiny budgets so the timeout path is fast under test.
            timeout: Duration::from_millis(120),
            poll_interval: Duration::from_millis(10),
            cooldown: Duration::from_millis(50),
        }
    }

    /// Simulate the host oneshot finishing its `systemctl restart`: write the
    /// completion stamp with a current mtime (i.e. after the signal).
    fn write_stamp(config: &ReclaimConfig) {
        std::fs::create_dir_all(config.stamp_path.parent().unwrap()).unwrap();
        std::fs::write(&config.stamp_path, "1\n").unwrap();
    }

    // spec: spotify-speaker-reclaim/orchestrator-signals-reclaim-without-host-privilege
    #[tokio::test]
    async fn signal_writes_sentinel_then_cooldown_suppresses_rewrite() {
        let dir = TempDir::new().unwrap();
        let client = ReclaimClient::new(cfg(&dir));
        let path = client.config.sentinel_path.clone();

        assert_eq!(client.signal().await.unwrap(), SignalOutcome::Signalled);
        assert!(path.exists(), "sentinel must be written on first signal");

        // Immediately again → within cooldown → not rewritten.
        assert_eq!(client.signal().await.unwrap(), SignalOutcome::Cooldown);

        // After the cooldown elapses, a fresh signal is allowed again.
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(client.signal().await.unwrap(), SignalOutcome::Signalled);
    }

    #[tokio::test]
    async fn reclaim_returns_value_when_device_reappears_within_window() {
        let dir = TempDir::new().unwrap();
        let client = ReclaimClient::new(cfg(&dir));

        // Simulate the host restart completing shortly after the signal.
        let config = client.config.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            write_stamp(&config);
        });

        // Device is absent for the first two probes, then reappears.
        let calls = AtomicUsize::new(0);
        let got = client
            .reclaim_for(|| {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n >= 2 {
                        Some("kitchen-id")
                    } else {
                        None
                    }
                }
            })
            .await;
        assert_eq!(got, Some("kitchen-id"));
        assert!(client.config.sentinel_path.exists());
    }

    #[tokio::test]
    async fn reclaim_times_out_when_device_never_returns() {
        let dir = TempDir::new().unwrap();
        let client = ReclaimClient::new(cfg(&dir));
        write_stamp_after(&client.config, Duration::from_millis(20));

        let got: Option<&str> = client.reclaim_for(|| async { None }).await;
        assert_eq!(got, None, "must time out when the device never reappears");
    }

    /// Regression for the 2026-07-11 race (spec: "The dying pre-restart
    /// librespot cannot satisfy the re-registration probe"): the wedged old
    /// librespot re-registers `Radiobox` in its reconnect loop before the
    /// host restart completes. Device-list presence WITHOUT a post-signal
    /// completion stamp must keep polling, not return the zombie.
    // spec: spotify-speaker-reclaim/the-dying-pre-restart-librespot-cannot-satisfy-the-re-registration-probe
    #[tokio::test]
    async fn zombie_presence_without_stamp_never_satisfies_the_poll() {
        let dir = TempDir::new().unwrap();
        let client = ReclaimClient::new(cfg(&dir));

        // Probe always sees the (zombie) device; no stamp is ever written.
        let got: Option<&str> = client.reclaim_for(|| async { Some("zombie") }).await;
        assert_eq!(
            got, None,
            "presence without a post-signal stamp must not be accepted"
        );
    }

    /// A stamp left over from an earlier restart (mtime before this signal)
    /// is not evidence that THIS restart completed.
    // spec: spotify-speaker-reclaim/the-dying-pre-restart-librespot-cannot-satisfy-the-re-registration-probe
    #[tokio::test]
    async fn stale_stamp_from_an_earlier_restart_is_rejected() {
        let dir = TempDir::new().unwrap();
        let client = ReclaimClient::new(cfg(&dir));

        write_stamp(&client.config);
        // Ensure the signal wall-time strictly postdates the stale stamp.
        tokio::time::sleep(Duration::from_millis(20)).await;

        let got: Option<&str> = client.reclaim_for(|| async { Some("zombie") }).await;
        assert_eq!(got, None, "a pre-signal stamp must not be accepted");
    }

    /// Stamp + presence together succeed, and the same window can be waited
    /// on again (the transfer-500 retry re-enters the remaining window).
    // spec: spotify-speaker-reclaim/transfer-failure-on-the-post-reclaim-retry-is-retried-within-the-window
    #[tokio::test]
    async fn restart_wait_is_reentrant_within_the_window() {
        let dir = TempDir::new().unwrap();
        let mut config = cfg(&dir);
        config.timeout = Duration::from_millis(300);
        let client = ReclaimClient::new(config);

        let wait = client.begin_restart_wait().await.expect("signalled");
        write_stamp(&client.config);

        let first = wait.wait_for(|| async { Some("kitchen-id") }).await;
        assert_eq!(first, Some("kitchen-id"));

        // Transfer 500'd — the caller re-enters the same window and polls again.
        let second = wait.wait_for(|| async { Some("kitchen-id") }).await;
        assert_eq!(second, Some("kitchen-id"));
    }

    /// Spawn the host-restart simulation: stamp written after `delay`.
    fn write_stamp_after(config: &ReclaimConfig, delay: Duration) {
        let config = config.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            write_stamp(&config);
        });
    }

    #[tokio::test]
    async fn disabled_reclaim_is_a_noop_and_does_not_signal() {
        let dir = TempDir::new().unwrap();
        let mut config = cfg(&dir);
        config.enabled = false;
        let client = ReclaimClient::new(config);

        let got: Option<&str> = client.reclaim_for(|| async { Some("kitchen-id") }).await;
        assert_eq!(got, None, "disabled reclaim must not probe or signal");
        assert!(
            !client.config.sentinel_path.exists(),
            "disabled reclaim must not write the sentinel"
        );
    }
}
