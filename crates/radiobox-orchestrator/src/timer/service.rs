//! Single-timer state, persistence, and a tokio poller that emits a
//! [`TimerFireEvent`] when the timer's wall-clock target passes.
//!
//! Wall-clock (not monotonic) is intentional: timers should fire at the
//! time the user expected even if the orchestrator was restarted between
//! `set` and `fire`. See `voice-timers/design.md` Decision 2.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    pub id: Uuid,
    #[serde(with = "duration_secs")]
    pub duration: Duration,
    pub started_at: DateTime<Utc>,
    pub paused_at: Option<DateTime<Utc>>,
}

impl Timer {
    /// Time elapsed against this timer at `now`. While paused, elapsed
    /// is frozen at the pause moment.
    pub fn elapsed(&self, now: DateTime<Utc>) -> Duration {
        let reference = self.paused_at.unwrap_or(now);
        let ms = (reference - self.started_at).num_milliseconds().max(0) as u64;
        Duration::from_millis(ms)
    }

    /// `Some(remaining)` if the timer has not yet expired, `None` if it
    /// has reached zero or gone negative.
    pub fn remaining(&self, now: DateTime<Utc>) -> Option<Duration> {
        let elapsed = self.elapsed(now);
        if elapsed >= self.duration {
            None
        } else {
            Some(self.duration - elapsed)
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    pub fn should_fire(&self, now: DateTime<Utc>) -> bool {
        !self.is_paused() && self.remaining(now).is_none()
    }
}

mod duration_secs {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(d.as_secs())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        let secs = u64::deserialize(d)?;
        Ok(Duration::from_secs(secs))
    }
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> DateTime<Utc>;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimerFireEvent {
    pub timer: Timer,
}

pub struct TimerService {
    state: Mutex<Option<Timer>>,
    storage_path: PathBuf,
    clock: Arc<dyn Clock>,
}

impl TimerService {
    pub fn new(storage_path: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> Self {
        Self {
            state: Mutex::new(None),
            storage_path: storage_path.into(),
            clock,
        }
    }

    pub fn storage_path(&self) -> &Path {
        &self.storage_path
    }

    /// Read the persisted timer (if any) into memory. Malformed or
    /// unreadable files are logged and discarded — the orchestrator
    /// SHALL NOT crash on a bad state file (design decision).
    pub fn load_from_disk(&self) {
        let bytes = match std::fs::read(&self.storage_path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                warn!(
                    err = %e,
                    path = %self.storage_path.display(),
                    "failed to read timer state, starting empty"
                );
                return;
            }
        };
        match serde_json::from_slice::<Timer>(&bytes) {
            Ok(t) => {
                info!(id = %t.id, duration_secs = t.duration.as_secs(), "loaded persisted timer");
                *self.state.lock().unwrap() = Some(t);
            }
            Err(e) => {
                warn!(
                    err = %e,
                    path = %self.storage_path.display(),
                    "malformed timer state, discarding"
                );
            }
        }
    }

    fn persist(&self, state: &Option<Timer>) {
        let result = match state {
            Some(t) => {
                if let Some(parent) = self.storage_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                serde_json::to_vec_pretty(t)
                    .map_err(std::io::Error::other)
                    .and_then(|b| std::fs::write(&self.storage_path, b))
            }
            None => match std::fs::remove_file(&self.storage_path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            },
        };
        if let Err(e) = result {
            warn!(err = %e, path = %self.storage_path.display(), "failed to persist timer state");
        }
    }

    pub fn snapshot(&self) -> Option<Timer> {
        self.state.lock().unwrap().clone()
    }

    /// Snapshot of the current timer plus remaining time evaluated at the
    /// service clock (`Duration::ZERO` if expired, mirroring
    /// `Timer::remaining`'s `.unwrap_or(ZERO)` call-site convention).
    pub fn snapshot_with_remaining(&self) -> Option<(Timer, Duration)> {
        let now = self.clock.now();
        self.snapshot().map(|t| {
            let remaining = t.remaining(now).unwrap_or(Duration::ZERO);
            (t, remaining)
        })
    }

    pub fn set(&self, duration: Duration) -> Timer {
        self.set_at(duration, self.clock.now())
    }

    pub fn set_at(&self, duration: Duration, now: DateTime<Utc>) -> Timer {
        let timer = Timer {
            id: Uuid::new_v4(),
            duration,
            started_at: now,
            paused_at: None,
        };
        let mut s = self.state.lock().unwrap();
        *s = Some(timer.clone());
        self.persist(&s);
        timer
    }

    pub fn cancel(&self) -> Option<Timer> {
        let mut s = self.state.lock().unwrap();
        let prev = s.take();
        self.persist(&s);
        prev
    }

    pub fn pause(&self) -> Option<Timer> {
        self.pause_at(self.clock.now())
    }

    pub fn pause_at(&self, now: DateTime<Utc>) -> Option<Timer> {
        let mut s = self.state.lock().unwrap();
        if let Some(t) = s.as_mut() {
            if t.paused_at.is_none() {
                t.paused_at = Some(now);
            }
        }
        let snap = s.clone();
        self.persist(&s);
        snap
    }

    pub fn resume(&self) -> Option<Timer> {
        self.resume_at(self.clock.now())
    }

    pub fn resume_at(&self, now: DateTime<Utc>) -> Option<Timer> {
        let mut s = self.state.lock().unwrap();
        if let Some(t) = s.as_mut() {
            if let Some(paused_at) = t.paused_at.take() {
                let pause_span = (now - paused_at).num_milliseconds().max(0);
                t.started_at = t.started_at + chrono::Duration::milliseconds(pause_span);
            }
        }
        let snap = s.clone();
        self.persist(&s);
        snap
    }

    pub fn extend(&self, delta: Duration) -> Option<Timer> {
        let mut s = self.state.lock().unwrap();
        if let Some(t) = s.as_mut() {
            t.duration += delta;
        }
        let snap = s.clone();
        self.persist(&s);
        snap
    }

    pub fn remaining(&self) -> Option<Duration> {
        self.remaining_at(self.clock.now())
    }

    pub fn remaining_at(&self, now: DateTime<Utc>) -> Option<Duration> {
        self.state
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|t| t.remaining(now))
    }

    /// Examine the current timer at `now`; if it should fire, clear
    /// the state and return the fire event. Idempotent — a second tick
    /// after firing returns `None`.
    pub fn tick_at(&self, now: DateTime<Utc>) -> Option<TimerFireEvent> {
        let mut s = self.state.lock().unwrap();
        let should_fire = s.as_ref().map(|t| t.should_fire(now)).unwrap_or(false);
        if should_fire {
            let timer = s.take().unwrap();
            self.persist(&s);
            Some(TimerFireEvent { timer })
        } else {
            None
        }
    }

    pub fn tick(&self) -> Option<TimerFireEvent> {
        self.tick_at(self.clock.now())
    }
}

/// Spawn a background tokio task that polls `service` once per second
/// and forwards fire events through `fire_tx`. Stops when the receiver
/// is dropped.
pub fn spawn_poller(
    service: Arc<TimerService>,
    fire_tx: mpsc::UnboundedSender<TimerFireEvent>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if let Some(ev) = service.tick() {
                if fire_tx.send(ev).is_err() {
                    break;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex as StdMutex;

    use chrono::TimeZone;
    use tempfile::TempDir;

    struct FixedClock(StdMutex<DateTime<Utc>>);

    impl FixedClock {
        fn new(t: DateTime<Utc>) -> Arc<Self> {
            Arc::new(Self(StdMutex::new(t)))
        }
        fn advance(&self, d: chrono::Duration) {
            let mut g = self.0.lock().unwrap();
            *g = *g + d;
        }
        fn set(&self, t: DateTime<Utc>) {
            *self.0.lock().unwrap() = t;
        }
    }

    impl Clock for FixedClock {
        fn now(&self) -> DateTime<Utc> {
            *self.0.lock().unwrap()
        }
    }

    fn epoch() -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000, 0).unwrap()
    }

    fn temp_path(dir: &TempDir) -> PathBuf {
        dir.path().join("timer.json")
    }

    #[test]
    fn set_creates_running_timer_with_full_remaining() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());

        let t = svc.set(Duration::from_secs(600));
        assert_eq!(t.duration, Duration::from_secs(600));
        assert_eq!(t.paused_at, None);
        assert_eq!(svc.remaining(), Some(Duration::from_secs(600)));
    }

    #[test]
    fn remaining_decreases_with_clock() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600));

        clock.advance(chrono::Duration::seconds(120));
        assert_eq!(svc.remaining(), Some(Duration::from_secs(480)));
    }

    #[test]
    fn pause_freezes_remaining_then_resume_continues() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600));

        clock.advance(chrono::Duration::seconds(100));
        svc.pause();
        // Remaining should be frozen at 500s through any clock advance.
        clock.advance(chrono::Duration::seconds(300));
        assert_eq!(svc.remaining(), Some(Duration::from_secs(500)));

        svc.resume();
        // After resume, advancing the clock continues to consume remaining.
        clock.advance(chrono::Duration::seconds(50));
        assert_eq!(svc.remaining(), Some(Duration::from_secs(450)));
    }

    #[test]
    fn extend_increases_remaining() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600));
        clock.advance(chrono::Duration::seconds(100));

        svc.extend(Duration::from_secs(300));
        assert_eq!(svc.remaining(), Some(Duration::from_secs(800))); // 500 left + 300 added
    }

    #[test]
    fn cancel_clears_state_and_removes_file() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(&path, clock);
        svc.set(Duration::from_secs(600));
        assert!(path.exists(), "set should persist a file");

        let prev = svc.cancel();
        assert!(prev.is_some());
        assert_eq!(svc.snapshot(), None);
        assert!(!path.exists(), "cancel should remove the persistence file");
    }

    #[test]
    fn persistence_roundtrip_via_file() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());

        let svc = TimerService::new(&path, clock.clone());
        let original = svc.set(Duration::from_secs(600));
        clock.advance(chrono::Duration::seconds(120));
        svc.pause(); // pause to test the paused_at field round-trips

        // Drop the service, simulate orchestrator restart.
        drop(svc);
        let svc2 = TimerService::new(&path, clock.clone());
        svc2.load_from_disk();

        let loaded = svc2.snapshot().expect("loaded timer");
        assert_eq!(loaded.id, original.id);
        assert_eq!(loaded.duration, original.duration);
        assert_eq!(loaded.started_at, original.started_at);
        assert!(loaded.paused_at.is_some());
        assert_eq!(svc2.remaining(), Some(Duration::from_secs(480)));
    }

    #[test]
    fn malformed_persistence_file_is_discarded() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        std::fs::write(&path, b"not valid json {{").unwrap();

        let svc = TimerService::new(&path, FixedClock::new(epoch()));
        svc.load_from_disk();
        assert_eq!(
            svc.snapshot(),
            None,
            "malformed file must not crash or load"
        );
    }

    #[test]
    fn missing_persistence_file_starts_empty() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        // No file created.

        let svc = TimerService::new(&path, FixedClock::new(epoch()));
        svc.load_from_disk();
        assert_eq!(svc.snapshot(), None);
    }

    #[test]
    fn tick_clears_timer_and_emits_event_on_fire() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(&path, clock.clone());
        svc.set(Duration::from_secs(60));

        // Before expiry: no fire.
        clock.advance(chrono::Duration::seconds(30));
        assert!(svc.tick().is_none());
        assert!(svc.snapshot().is_some());

        // After expiry: fires once.
        clock.advance(chrono::Duration::seconds(31));
        let ev = svc.tick().expect("should fire");
        assert_eq!(ev.timer.duration, Duration::from_secs(60));
        assert_eq!(svc.snapshot(), None, "fired timer must be cleared");
        assert!(!path.exists(), "fired timer state file must be removed");

        // Idempotent: a second tick does not re-fire.
        assert!(svc.tick().is_none());
    }

    #[test]
    fn restart_catchup_fires_on_first_tick() {
        // Simulate: a 60s timer started at T0, orchestrator was down,
        // the wall clock is now T0+90s. On first tick after load, it must fire.
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());

        let svc1 = TimerService::new(&path, clock.clone());
        svc1.set(Duration::from_secs(60));
        drop(svc1);

        clock.set(epoch() + chrono::Duration::seconds(90));

        let svc2 = TimerService::new(&path, clock.clone());
        svc2.load_from_disk();
        let ev = svc2
            .tick()
            .expect("expired-on-load timer must fire on first tick");
        assert_eq!(ev.timer.duration, Duration::from_secs(60));
        assert_eq!(svc2.snapshot(), None);
    }

    #[test]
    fn paused_timer_does_not_fire_after_target_passed() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60));
        clock.advance(chrono::Duration::seconds(10));
        svc.pause();

        // Advance past the original target — paused, so no fire.
        clock.advance(chrono::Duration::seconds(120));
        assert!(svc.tick().is_none());
        assert!(svc.snapshot().is_some(), "paused timer must not be cleared");
    }

    #[test]
    fn pause_when_already_paused_is_idempotent() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600));
        clock.advance(chrono::Duration::seconds(50));
        svc.pause();
        let first_pause = svc.snapshot().unwrap().paused_at;

        clock.advance(chrono::Duration::seconds(30));
        svc.pause();
        let second_pause = svc.snapshot().unwrap().paused_at;

        assert_eq!(
            first_pause, second_pause,
            "second pause must not reset paused_at"
        );
    }

    #[test]
    fn resume_when_not_paused_is_no_op() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600));
        let before = svc.snapshot().unwrap();

        svc.resume();
        let after = svc.snapshot().unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn set_overwrites_existing_timer() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60));
        let id1 = svc.snapshot().unwrap().id;

        svc.set(Duration::from_secs(300));
        let t2 = svc.snapshot().unwrap();
        assert_ne!(t2.id, id1, "second set must produce a fresh id");
        assert_eq!(t2.duration, Duration::from_secs(300));
    }

    #[tokio::test]
    async fn poller_emits_fire_event_through_channel() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = Arc::new(TimerService::new(temp_path(&dir), clock.clone()));
        // Pre-set an already-expired timer so the very first tick fires.
        svc.set(Duration::from_secs(1));
        clock.advance(chrono::Duration::seconds(2));

        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = spawn_poller(svc.clone(), tx);

        let ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("poller should emit within 3s")
            .expect("channel must yield event");
        assert_eq!(ev.timer.duration, Duration::from_secs(1));

        handle.abort();
    }

    #[test]
    fn snapshot_with_remaining_returns_timer_and_remaining() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600));

        clock.advance(chrono::Duration::seconds(120));

        let Some((timer, remaining)) = svc.snapshot_with_remaining() else {
            panic!("expected Some((Timer, Duration))");
        };
        assert_eq!(timer.duration, Duration::from_secs(600));
        assert_eq!(remaining, Duration::from_secs(480));
    }

    #[test]
    fn snapshot_with_remaining_returns_none_when_no_timer() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock);

        assert!(
            svc.snapshot_with_remaining().is_none(),
            "no set() called — should return None"
        );
    }

    #[test]
    fn snapshot_with_remaining_returns_zero_for_expired_timer() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60));

        clock.advance(chrono::Duration::seconds(90));

        let Some((timer, remaining)) = svc.snapshot_with_remaining() else {
            panic!("expected Some even after expiry");
        };
        assert_eq!(timer.duration, Duration::from_secs(60));
        assert_eq!(remaining, Duration::ZERO);
    }

    #[test]
    fn snapshot_with_remaining_freezes_remaining_when_paused() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600));

        clock.advance(chrono::Duration::seconds(100));
        svc.pause();
        // Remaining must stay frozen at 500s through any clock advance, and
        // the snapshot must report the paused state from the same instant.
        clock.advance(chrono::Duration::seconds(300));

        let Some((timer, remaining)) = svc.snapshot_with_remaining() else {
            panic!("expected Some for a paused timer");
        };
        assert!(timer.is_paused(), "snapshot must report paused");
        assert_eq!(remaining, Duration::from_secs(500));
    }
}
