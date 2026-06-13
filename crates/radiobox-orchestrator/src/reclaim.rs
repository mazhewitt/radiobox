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
/// the config and the last-signal timestamp for cooldown bookkeeping.
pub struct ReclaimClient {
    config: ReclaimConfig,
    last_signal: Mutex<Option<Instant>>,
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
        if let Some(t) = *last {
            if t.elapsed() < self.config.cooldown {
                return Ok(SignalOutcome::Cooldown);
            }
        }
        write_sentinel(&self.config.sentinel_path)?;
        *last = Some(Instant::now());
        Ok(SignalOutcome::Signalled)
    }

    /// Full reclaim: signal the host trigger, then poll `probe` until it yields
    /// a value or the timeout elapses. `probe` is the device-presence probe,
    /// injected so the timeout logic stays unit-testable without a live
    /// `SpotifyClient`. Returns the probed value on reappearance, or `None` if
    /// reclaim is disabled, the sentinel write fails, or the device does not
    /// return within the timeout.
    pub async fn reclaim_for<T, F, Fut>(&self, mut probe: F) -> Option<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Option<T>>,
    {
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

        let deadline = Instant::now() + self.config.timeout;
        loop {
            if let Some(value) = probe().await {
                info!(target: "reclaim", "Radiobox re-registered after reclaim");
                return Some(value);
            }
            if Instant::now() >= deadline {
                warn!(
                    target: "reclaim",
                    timeout_ms = self.config.timeout.as_millis() as u64,
                    "Radiobox did not re-register within the reclaim timeout"
                );
                return None;
            }
            tokio::time::sleep(self.config.poll_interval).await;
        }
    }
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
            // Tiny budgets so the timeout path is fast under test.
            timeout: Duration::from_millis(120),
            poll_interval: Duration::from_millis(10),
            cooldown: Duration::from_millis(50),
        }
    }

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

        let got: Option<&str> = client.reclaim_for(|| async { None }).await;
        assert_eq!(got, None, "must time out when the device never reappears");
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
