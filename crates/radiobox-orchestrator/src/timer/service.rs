//! Multi-timer state, persistence, and a tokio poller that emits a
//! [`TimerFireEvent`] when a timer's wall-clock target passes.
//!
//! Wall-clock (not monotonic) is intentional: timers should fire at the
//! time the user expected even if the orchestrator was restarted between
//! `set` and `fire`. See `voice-timers/design.md` Decision 2.
//!
//! multi-timer-core (group 1): the service holds a small collection
//! (`Vec<Timer>`, cap 4) instead of a single slot. Every op takes a
//! [`Selector`] so the *skill layer* decides the defaulting policy — the
//! voice surface in this change always passes [`Selector::MostRecent`],
//! preserving today's single-timer behaviour exactly when 0 or 1 timers
//! are running. [`Selector::RequireUnambiguous`] and the `Ambiguous`
//! result exist for issue 05's future clarify dialogue; unused here.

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
    /// Voice-facing label (e.g. "pasta"). `None` for the common
    /// unlabelled case. Label-aware utterances are issue 05 — this
    /// change only carries the field and the case-insensitive selector
    /// match.
    #[serde(default)]
    pub label: Option<String>,
    #[serde(with = "duration_secs")]
    pub duration: Duration,
    pub started_at: DateTime<Utc>,
    pub paused_at: Option<DateTime<Utc>>,
    /// Set (on both) when another timer is added while this one is
    /// pending. Only a timer that coexisted announces itself when it
    /// fires; a lone timer stays chime-only (multi-timer fire pipeline).
    #[serde(default)]
    pub coexisted: bool,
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

/// How an op picks which timer to act on when the caller didn't name one
/// explicitly. The skill layer — not the service — decides which policy
/// applies to a given voice command; see module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    /// Match the timer whose label equals this string, case-insensitively.
    /// Issue 05 (label-aware utterances) is the only intended caller today;
    /// carried here so the API shape exists ahead of that work.
    Label(String),
    /// No explicit selector: the only running timer, or — with several —
    /// the most recently `set` one. This is today's voice behaviour and
    /// is what every current skill-layer call site uses.
    MostRecent,
    /// No explicit selector, and ambiguity must be surfaced rather than
    /// silently resolved. Exists for issue 05's clarify dialogue; no
    /// current call site uses it.
    RequireUnambiguous,
}

/// Result of resolving a [`Selector`] against the current collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selected<T> {
    /// Selector matched exactly one timer; the op's result.
    One(T),
    /// Selector matched no timer (empty collection, or an unknown label).
    None,
    /// Selector could not disambiguate; the full set of candidates that
    /// matched. Only produced by [`Selector::RequireUnambiguous`] with two
    /// or more timers, or by a duplicate (non-unique) label match.
    Ambiguous(Vec<Timer>),
}

impl<T> Selected<T> {
    /// Collapse to `Option<T>` for [`Selector::MostRecent`] call sites,
    /// where `Ambiguous` is unreachable by construction (`select()` never
    /// returns it for `MostRecent`). Defensive fallback to `None` rather
    /// than panicking on the voice path if that invariant ever breaks.
    pub fn expect_most_recent(self) -> Option<T> {
        match self {
            Selected::One(t) => Some(t),
            Selected::None => None,
            Selected::Ambiguous(_) => {
                debug_assert!(false, "MostRecent selector produced Ambiguous");
                None
            }
        }
    }
}

/// Outcome of [`TimerService::set`] / [`TimerService::set_at`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetOutcome {
    Created(Timer),
    /// Cap (4) reached — refuse rather than evict a running timer
    /// (2026-07-21 triage decision, `.scratch/timer-improvements/03`).
    AtCap {
        candidates: Vec<Timer>,
    },
}

/// Maximum concurrent timers. At the cap, `set` refuses rather than
/// evicting a running timer — see `SetOutcome::AtCap`.
const MAX_TIMERS: usize = 4;

enum SelectIndex {
    One(usize),
    None,
    Ambiguous(Vec<usize>),
}

fn select(timers: &[Timer], selector: &Selector) -> SelectIndex {
    match selector {
        Selector::Label(label) => {
            let matches: Vec<usize> = timers
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    t.label
                        .as_deref()
                        .is_some_and(|l| l.eq_ignore_ascii_case(label))
                })
                .map(|(i, _)| i)
                .collect();
            match matches.len() {
                0 => SelectIndex::None,
                1 => SelectIndex::One(matches[0]),
                _ => SelectIndex::Ambiguous(matches),
            }
        }
        Selector::MostRecent => {
            if timers.is_empty() {
                SelectIndex::None
            } else {
                // Most recently `set` — the LAST vec element. `set_at`
                // appends and removals use order-preserving `Vec::remove`,
                // so insertion order IS set order. Deliberately not keyed
                // off `started_at`: `resume_at` shifts that field forward
                // by the pause span, so a paused-and-resumed older timer
                // would otherwise outrank a genuinely newer one.
                SelectIndex::One(timers.len() - 1)
            }
        }
        Selector::RequireUnambiguous => match timers.len() {
            0 => SelectIndex::None,
            1 => SelectIndex::One(0),
            _ => SelectIndex::Ambiguous((0..timers.len()).collect()),
        },
    }
}

fn candidates(timers: &[Timer], idxs: &[usize]) -> Vec<Timer> {
    idxs.iter().map(|&i| timers[i].clone()).collect()
}

/// On-disk shape for the multi-timer-core persistence format
/// (multi-timer-core group 2). Versioned so a future format change can
/// keep reading old files the same way this one reads the pre-multi-timer
/// bare-`Timer` shape. NOTE: `version` is written but deliberately NOT
/// validated on load today — files are matched loosely by shape (envelope
/// vs bare `Timer`), and a future format that needs different semantics
/// must add the version-dispatch itself. Rollback to a pre-envelope build
/// is lossy-but-safe by design: the old loader discards the envelope as
/// unparseable and starts empty (documented in the change proposal).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedTimers {
    version: u32,
    timers: Vec<Timer>,
}

/// Current persistence format version written by `persist`.
const PERSIST_VERSION: u32 = 2;

pub struct TimerService {
    state: Mutex<Vec<Timer>>,
    storage_path: PathBuf,
    clock: Arc<dyn Clock>,
}

impl TimerService {
    pub fn new(storage_path: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> Self {
        Self {
            state: Mutex::new(Vec::new()),
            storage_path: storage_path.into(),
            clock,
        }
    }

    pub fn storage_path(&self) -> &Path {
        &self.storage_path
    }

    /// Read the persisted timers (if any) into memory. Malformed or
    /// unreadable files are logged and discarded — the orchestrator
    /// SHALL NOT crash on a bad state file (design decision).
    ///
    /// Accepts both the current v2 envelope (`{"version": 2, "timers":
    /// [...]}`) and the legacy pre-multi-timer-core bare-`Timer` shape,
    /// migrating the latter to a single-element collection, so a running
    /// timer survives the upgrade deploy either way round.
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

        if let Ok(envelope) = serde_json::from_slice::<PersistedTimers>(&bytes) {
            info!(
                count = envelope.timers.len(),
                version = envelope.version,
                "loaded persisted timers"
            );
            *self.state.lock().unwrap() = envelope.timers;
            return;
        }

        // Fall back to the legacy (pre-multi-timer-core) bare-`Timer`
        // shape: a v2 envelope always has a `version`/`timers` object, so
        // there's no ambiguity between the two shapes.
        match serde_json::from_slice::<Timer>(&bytes) {
            Ok(t) => {
                info!(
                    id = %t.id,
                    duration_secs = t.duration.as_secs(),
                    "loaded legacy v1 timer state, migrated to a single-element collection"
                );
                *self.state.lock().unwrap() = vec![t];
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

    /// Write the current collection to disk as the versioned envelope, or
    /// remove the file entirely when the collection is empty (unchanged
    /// behaviour from group 1). Callers only invoke this when something
    /// actually changed — see the `Selected::One`-only call sites below.
    fn persist(&self, timers: &[Timer]) {
        let result = if timers.is_empty() {
            match std::fs::remove_file(&self.storage_path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        } else {
            if let Some(parent) = self.storage_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            let envelope = PersistedTimers {
                version: PERSIST_VERSION,
                timers: timers.to_vec(),
            };
            serde_json::to_vec_pretty(&envelope)
                .map_err(std::io::Error::other)
                .and_then(|b| std::fs::write(&self.storage_path, b))
        };
        if let Err(e) = result {
            warn!(err = %e, path = %self.storage_path.display(), "failed to persist timer state");
        }
    }

    /// All timers currently running/paused, in no particular order.
    pub fn snapshot(&self) -> Vec<Timer> {
        self.state.lock().unwrap().clone()
    }

    /// Selector-scoped snapshot plus remaining time evaluated at the
    /// service clock (`Duration::ZERO` if expired, mirroring
    /// `Timer::remaining`'s `.unwrap_or(ZERO)` call-site convention).
    pub fn snapshot_with_remaining(&self, selector: Selector) -> Selected<(Timer, Duration)> {
        let now = self.clock.now();
        let s = self.state.lock().unwrap();
        match select(&s, &selector) {
            SelectIndex::None => Selected::None,
            SelectIndex::Ambiguous(idxs) => Selected::Ambiguous(candidates(&s, &idxs)),
            SelectIndex::One(idx) => {
                let t = s[idx].clone();
                let remaining = t.remaining(now).unwrap_or(Duration::ZERO);
                Selected::One((t, remaining))
            }
        }
    }

    /// Add a new timer. Adds rather than replaces; refuses at the cap
    /// (`MAX_TIMERS`) rather than evicting a running timer.
    pub fn set(&self, duration: Duration, label: Option<String>) -> SetOutcome {
        self.set_at(duration, label, self.clock.now())
    }

    pub fn set_at(
        &self,
        duration: Duration,
        label: Option<String>,
        now: DateTime<Utc>,
    ) -> SetOutcome {
        let mut s = self.state.lock().unwrap();
        if s.len() >= MAX_TIMERS {
            return SetOutcome::AtCap {
                candidates: s.clone(),
            };
        }
        let coexisted = !s.is_empty();
        for t in s.iter_mut() {
            t.coexisted = true;
        }
        let timer = Timer {
            id: Uuid::new_v4(),
            label,
            duration,
            started_at: now,
            paused_at: None,
            coexisted,
        };
        s.push(timer.clone());
        self.persist(&s);
        SetOutcome::Created(timer)
    }

    /// Cancel the selected timer, returning its pre-cancel state.
    pub fn cancel(&self, selector: Selector) -> Selected<Timer> {
        let mut s = self.state.lock().unwrap();
        match select(&s, &selector) {
            SelectIndex::None => Selected::None,
            SelectIndex::Ambiguous(idxs) => Selected::Ambiguous(candidates(&s, &idxs)),
            SelectIndex::One(idx) => {
                let removed = s.remove(idx);
                self.persist(&s);
                Selected::One(removed)
            }
        }
    }

    /// Cancel every timer, returning the ones that were running/paused.
    /// Used by `stop_everything`.
    pub fn cancel_all(&self) -> Vec<Timer> {
        let mut s = self.state.lock().unwrap();
        let prev = std::mem::take(&mut *s);
        self.persist(&s);
        prev
    }

    pub fn pause(&self, selector: Selector) -> Selected<Timer> {
        self.pause_at(selector, self.clock.now())
    }

    pub fn pause_at(&self, selector: Selector, now: DateTime<Utc>) -> Selected<Timer> {
        let mut s = self.state.lock().unwrap();
        match select(&s, &selector) {
            SelectIndex::None => Selected::None,
            SelectIndex::Ambiguous(idxs) => Selected::Ambiguous(candidates(&s, &idxs)),
            SelectIndex::One(idx) => {
                if s[idx].paused_at.is_none() {
                    s[idx].paused_at = Some(now);
                }
                let snap = s[idx].clone();
                self.persist(&s);
                Selected::One(snap)
            }
        }
    }

    pub fn resume(&self, selector: Selector) -> Selected<Timer> {
        self.resume_at(selector, self.clock.now())
    }

    pub fn resume_at(&self, selector: Selector, now: DateTime<Utc>) -> Selected<Timer> {
        let mut s = self.state.lock().unwrap();
        match select(&s, &selector) {
            SelectIndex::None => Selected::None,
            SelectIndex::Ambiguous(idxs) => Selected::Ambiguous(candidates(&s, &idxs)),
            SelectIndex::One(idx) => {
                if let Some(paused_at) = s[idx].paused_at.take() {
                    let pause_span = (now - paused_at).num_milliseconds().max(0);
                    s[idx].started_at =
                        s[idx].started_at + chrono::Duration::milliseconds(pause_span);
                }
                let snap = s[idx].clone();
                self.persist(&s);
                Selected::One(snap)
            }
        }
    }

    pub fn extend(&self, delta: Duration, selector: Selector) -> Selected<Timer> {
        let mut s = self.state.lock().unwrap();
        match select(&s, &selector) {
            SelectIndex::None => Selected::None,
            SelectIndex::Ambiguous(idxs) => Selected::Ambiguous(candidates(&s, &idxs)),
            SelectIndex::One(idx) => {
                s[idx].duration += delta;
                let snap = s[idx].clone();
                self.persist(&s);
                Selected::One(snap)
            }
        }
    }

    pub fn remaining(&self, selector: Selector) -> Selected<Duration> {
        self.remaining_at(selector, self.clock.now())
    }

    pub fn remaining_at(&self, selector: Selector, now: DateTime<Utc>) -> Selected<Duration> {
        let s = self.state.lock().unwrap();
        match select(&s, &selector) {
            SelectIndex::None => Selected::None,
            SelectIndex::Ambiguous(idxs) => Selected::Ambiguous(candidates(&s, &idxs)),
            SelectIndex::One(idx) => match s[idx].remaining(now) {
                Some(d) => Selected::One(d),
                None => Selected::None,
            },
        }
    }

    /// Examine timers at `now`; every expired-and-unpaused timer fires in
    /// this same call — not just the first one found — so two timers
    /// expiring within the same poll tick both produce a fire event
    /// rather than one waiting for the next tick a second later. Each
    /// fired timer is removed from the collection; a single persist
    /// covers the whole batch. Idempotent per-timer (already-removed
    /// timers can't fire again).
    pub fn tick_at(&self, now: DateTime<Utc>) -> Vec<TimerFireEvent> {
        let mut s = self.state.lock().unwrap();
        let mut fired = Vec::new();
        let mut i = 0;
        while i < s.len() {
            if s[i].should_fire(now) {
                fired.push(s.remove(i));
            } else {
                i += 1;
            }
        }
        if !fired.is_empty() {
            self.persist(&s);
        }
        fired
            .into_iter()
            .map(|timer| TimerFireEvent { timer })
            .collect()
    }

    pub fn tick(&self) -> Vec<TimerFireEvent> {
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
            let mut stop = false;
            for ev in service.tick() {
                if fire_tx.send(ev).is_err() {
                    stop = true;
                    break;
                }
            }
            if stop {
                break;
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

    // Convenience for tests that only care about the legacy 0/1-timer
    // voice behaviour: MostRecent + expect_most_recent collapses back to
    // the old Option<Timer>-shaped API.
    fn mr<T>(sel: Selected<T>) -> Option<T> {
        sel.expect_most_recent()
    }

    #[test]
    fn set_creates_running_timer_with_full_remaining() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());

        let SetOutcome::Created(t) = svc.set(Duration::from_secs(600), None) else {
            panic!("expected Created");
        };
        assert_eq!(t.duration, Duration::from_secs(600));
        assert_eq!(t.paused_at, None);
        assert_eq!(
            mr(svc.remaining(Selector::MostRecent)),
            Some(Duration::from_secs(600))
        );
    }

    #[test]
    fn remaining_decreases_with_clock() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);

        clock.advance(chrono::Duration::seconds(120));
        assert_eq!(
            mr(svc.remaining(Selector::MostRecent)),
            Some(Duration::from_secs(480))
        );
    }

    #[test]
    fn pause_freezes_remaining_then_resume_continues() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);

        clock.advance(chrono::Duration::seconds(100));
        svc.pause(Selector::MostRecent);
        // Remaining should be frozen at 500s through any clock advance.
        clock.advance(chrono::Duration::seconds(300));
        assert_eq!(
            mr(svc.remaining(Selector::MostRecent)),
            Some(Duration::from_secs(500))
        );

        svc.resume(Selector::MostRecent);
        // After resume, advancing the clock continues to consume remaining.
        clock.advance(chrono::Duration::seconds(50));
        assert_eq!(
            mr(svc.remaining(Selector::MostRecent)),
            Some(Duration::from_secs(450))
        );
    }

    #[test]
    fn extend_increases_remaining() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);
        clock.advance(chrono::Duration::seconds(100));

        svc.extend(Duration::from_secs(300), Selector::MostRecent);
        assert_eq!(
            mr(svc.remaining(Selector::MostRecent)),
            Some(Duration::from_secs(800))
        ); // 500 left + 300 added
    }

    #[test]
    fn cancel_clears_state_and_removes_file() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(&path, clock);
        svc.set(Duration::from_secs(600), None);
        assert!(path.exists(), "set should persist a file");

        let prev = mr(svc.cancel(Selector::MostRecent));
        assert!(prev.is_some());
        assert_eq!(svc.snapshot(), Vec::new());
        assert!(!path.exists(), "cancel should remove the persistence file");
    }

    #[test]
    fn persistence_roundtrip_via_file() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());

        let svc = TimerService::new(&path, clock.clone());
        let SetOutcome::Created(original) = svc.set(Duration::from_secs(600), None) else {
            panic!("expected Created");
        };
        clock.advance(chrono::Duration::seconds(120));
        svc.pause(Selector::MostRecent); // pause to test the paused_at field round-trips

        // Drop the service, simulate orchestrator restart.
        drop(svc);
        let svc2 = TimerService::new(&path, clock.clone());
        svc2.load_from_disk();

        let loaded = svc2.snapshot().into_iter().next().expect("loaded timer");
        assert_eq!(loaded.id, original.id);
        assert_eq!(loaded.duration, original.duration);
        assert_eq!(loaded.started_at, original.started_at);
        assert!(loaded.paused_at.is_some());
        assert_eq!(
            mr(svc2.remaining(Selector::MostRecent)),
            Some(Duration::from_secs(480))
        );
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
            Vec::new(),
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
        assert_eq!(svc.snapshot(), Vec::new());
    }

    #[test]
    fn coexisted_flag_marks_both_timers_only_when_they_overlap() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(&temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60), None);
        assert!(
            !svc.snapshot()[0].coexisted,
            "a lone timer has not coexisted"
        );

        svc.set(Duration::from_secs(120), None);
        assert!(svc.snapshot().iter().all(|t| t.coexisted), "both overlap");

        // Fire both; a fresh lone timer starts un-flagged again.
        clock.advance(chrono::Duration::seconds(121));
        let fired = svc.tick();
        assert!(fired.iter().all(|e| e.timer.coexisted));
        svc.set(Duration::from_secs(60), None);
        assert!(!svc.snapshot()[0].coexisted);
    }

    #[test]
    fn tick_clears_timer_and_emits_event_on_fire() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(&path, clock.clone());
        svc.set(Duration::from_secs(60), None);

        // Before expiry: no fire.
        clock.advance(chrono::Duration::seconds(30));
        assert!(svc.tick().is_empty());
        assert!(!svc.snapshot().is_empty());

        // After expiry: fires once.
        clock.advance(chrono::Duration::seconds(31));
        let events = svc.tick();
        assert_eq!(events.len(), 1, "should fire exactly once");
        assert_eq!(events[0].timer.duration, Duration::from_secs(60));
        assert_eq!(svc.snapshot(), Vec::new(), "fired timer must be cleared");
        assert!(!path.exists(), "fired timer state file must be removed");

        // Idempotent: a second tick does not re-fire.
        assert!(svc.tick().is_empty());
    }

    // spec: voice-timers/timer-fires-on-reload-if-target-time-passed-during-restart
    #[test]
    fn restart_catchup_fires_on_first_tick() {
        // Simulate: a 60s timer started at T0, orchestrator was down,
        // the wall clock is now T0+90s. On first tick after load, it must fire.
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());

        let svc1 = TimerService::new(&path, clock.clone());
        svc1.set(Duration::from_secs(60), None);
        drop(svc1);

        clock.set(epoch() + chrono::Duration::seconds(90));

        let svc2 = TimerService::new(&path, clock.clone());
        svc2.load_from_disk();
        let events = svc2.tick();
        assert_eq!(
            events.len(),
            1,
            "expired-on-load timer must fire on first tick"
        );
        assert_eq!(events[0].timer.duration, Duration::from_secs(60));
        assert_eq!(svc2.snapshot(), Vec::new());
    }

    #[test]
    fn paused_timer_does_not_fire_after_target_passed() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60), None);
        clock.advance(chrono::Duration::seconds(10));
        svc.pause(Selector::MostRecent);

        // Advance past the original target — paused, so no fire.
        clock.advance(chrono::Duration::seconds(120));
        assert!(svc.tick().is_empty());
        assert!(
            !svc.snapshot().is_empty(),
            "paused timer must not be cleared"
        );
    }

    // spec: voice-timers/same-tick-double-expiry-emits-two-fire-events
    #[test]
    fn same_tick_double_expiry_emits_two_fire_events() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        // Both timers set to expire at exactly the same instant, forcing
        // genuine same-tick expiry rather than staggered ticks.
        svc.set_at(Duration::from_secs(60), Some("pasta".into()), epoch());
        svc.set_at(Duration::from_secs(60), Some("oven".into()), epoch());
        assert_eq!(svc.snapshot().len(), 2);

        clock.advance(chrono::Duration::seconds(61));
        let events = svc.tick();
        assert_eq!(
            events.len(),
            2,
            "both timers expiring at the same instant must both fire in one tick"
        );
        let labels: Vec<_> = events.iter().map(|e| e.timer.label.clone()).collect();
        assert!(labels.contains(&Some("pasta".to_string())));
        assert!(labels.contains(&Some("oven".to_string())));
        assert_eq!(
            svc.snapshot(),
            Vec::new(),
            "both fired timers must be cleared"
        );
    }

    #[test]
    fn single_expiry_among_several_still_emits_one_event() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60), Some("pasta".into()));
        svc.set(Duration::from_secs(6000), Some("oven".into()));

        clock.advance(chrono::Duration::seconds(61));
        let events = svc.tick();
        assert_eq!(events.len(), 1, "only the expired timer should fire");
        assert_eq!(events[0].timer.label.as_deref(), Some("pasta"));
        assert_eq!(svc.snapshot().len(), 1, "the unexpired timer must remain");
    }

    #[test]
    fn paused_timer_among_expired_is_excluded_from_fire_events() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60), Some("pasta".into()));
        svc.set(Duration::from_secs(60), Some("oven".into()));

        clock.advance(chrono::Duration::seconds(10));
        svc.pause(Selector::Label("oven".into()));

        clock.advance(chrono::Duration::seconds(120));
        let events = svc.tick();
        assert_eq!(
            events.len(),
            1,
            "only the unpaused expired timer should fire"
        );
        assert_eq!(events[0].timer.label.as_deref(), Some("pasta"));

        let remaining_snap = svc.snapshot();
        assert_eq!(remaining_snap.len(), 1);
        assert_eq!(remaining_snap[0].label.as_deref(), Some("oven"));
        assert!(remaining_snap[0].is_paused());
    }

    #[test]
    fn pause_when_already_paused_is_idempotent() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);
        clock.advance(chrono::Duration::seconds(50));
        svc.pause(Selector::MostRecent);
        let first_pause = mr(svc.snapshot_with_remaining(Selector::MostRecent))
            .unwrap()
            .0
            .paused_at;

        clock.advance(chrono::Duration::seconds(30));
        svc.pause(Selector::MostRecent);
        let second_pause = mr(svc.snapshot_with_remaining(Selector::MostRecent))
            .unwrap()
            .0
            .paused_at;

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
        svc.set(Duration::from_secs(600), None);
        let before = svc.snapshot();

        svc.resume(Selector::MostRecent);
        let after = svc.snapshot();
        assert_eq!(before, after);
    }

    #[test]
    fn set_adds_instead_of_replacing() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        let SetOutcome::Created(t1) = svc.set(Duration::from_secs(60), None) else {
            panic!("expected Created");
        };

        let SetOutcome::Created(t2) = svc.set(Duration::from_secs(300), None) else {
            panic!("expected Created");
        };
        assert_ne!(t2.id, t1.id, "second set must produce a fresh id");

        let snap = svc.snapshot();
        assert_eq!(snap.len(), 2, "set must ADD, not replace");
        assert!(snap.iter().any(|t| t.id == t1.id));
        assert!(snap.iter().any(|t| t.id == t2.id));
    }

    #[test]
    fn two_timers_count_down_independently() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        let SetOutcome::Created(pasta) = svc.set(Duration::from_secs(600), Some("pasta".into()))
        else {
            panic!("expected Created");
        };
        let SetOutcome::Created(oven) = svc.set(Duration::from_secs(1200), Some("oven".into()))
        else {
            panic!("expected Created");
        };

        clock.advance(chrono::Duration::seconds(100));

        let pasta_remaining = mr(svc.remaining(Selector::Label("pasta".into()))).unwrap();
        let oven_remaining = mr(svc.remaining(Selector::Label("oven".into()))).unwrap();
        assert_eq!(pasta_remaining, Duration::from_secs(500));
        assert_eq!(oven_remaining, Duration::from_secs(1100));
        assert_ne!(pasta.id, oven.id);
    }

    #[test]
    fn pause_one_leaves_other_running() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), Some("pasta".into()));
        svc.set(Duration::from_secs(1200), Some("oven".into()));

        clock.advance(chrono::Duration::seconds(60));
        svc.pause(Selector::Label("pasta".into()));
        clock.advance(chrono::Duration::seconds(240));

        // Pasta stayed frozen at 540s remaining (600 - 60).
        assert_eq!(
            mr(svc.remaining(Selector::Label("pasta".into()))),
            Some(Duration::from_secs(540))
        );
        // Oven kept counting down through the full 300s elapsed.
        assert_eq!(
            mr(svc.remaining(Selector::Label("oven".into()))),
            Some(Duration::from_secs(900))
        );
    }

    #[test]
    fn label_selector_is_case_insensitive() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), Some("Pasta".into()));

        let found = mr(svc.snapshot_with_remaining(Selector::Label("PASTA".into())));
        assert!(found.is_some(), "label match must be case-insensitive");

        let found_mixed = mr(svc.snapshot_with_remaining(Selector::Label("pAsTa".into())));
        assert!(found_mixed.is_some());
    }

    #[test]
    fn unknown_label_selects_none() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), Some("pasta".into()));

        assert_eq!(svc.cancel(Selector::Label("oven".into())), Selected::None);
    }

    // spec: voice-timers/bare-cancel-with-two-timers-cancels-the-most-recent
    #[test]
    fn no_selector_default_with_several_picks_most_recent() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);
        clock.advance(chrono::Duration::seconds(10));
        let SetOutcome::Created(second) = svc.set(Duration::from_secs(300), None) else {
            panic!("expected Created");
        };

        let cancelled = mr(svc.cancel(Selector::MostRecent)).expect("should cancel one");
        assert_eq!(
            cancelled.id, second.id,
            "bare cancel with several timers must address the most-recently-set one"
        );
        assert_eq!(svc.snapshot().len(), 1, "the other timer must remain");
    }

    #[test]
    fn require_unambiguous_surfaces_ambiguous_with_several() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);
        svc.set(Duration::from_secs(300), None);

        match svc.cancel(Selector::RequireUnambiguous) {
            Selected::Ambiguous(candidates) => {
                assert_eq!(candidates.len(), 2);
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        assert_eq!(
            svc.snapshot().len(),
            2,
            "an ambiguous selection must not mutate any timer"
        );
    }

    #[test]
    fn require_unambiguous_with_one_timer_selects_it() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);

        match svc.cancel(Selector::RequireUnambiguous) {
            Selected::One(_) => {}
            other => panic!("expected One with a single timer, got {other:?}"),
        }
    }

    #[test]
    fn set_refuses_at_cap_leaving_all_running() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        for _ in 0..4 {
            let outcome = svc.set(Duration::from_secs(60), None);
            assert!(matches!(outcome, SetOutcome::Created(_)));
        }
        assert_eq!(svc.snapshot().len(), 4);

        match svc.set(Duration::from_secs(60), None) {
            SetOutcome::AtCap { candidates } => assert_eq!(candidates.len(), 4),
            other => panic!("expected AtCap at the 5th set, got {other:?}"),
        }
        assert_eq!(
            svc.snapshot().len(),
            4,
            "refusing at the cap must not evict any running timer"
        );
    }

    #[test]
    fn snapshot_with_remaining_returns_timer_and_remaining() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(600), None);

        clock.advance(chrono::Duration::seconds(120));

        let Some((timer, remaining)) = mr(svc.snapshot_with_remaining(Selector::MostRecent)) else {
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
            mr(svc.snapshot_with_remaining(Selector::MostRecent)).is_none(),
            "no set() called — should return None"
        );
    }

    #[test]
    fn snapshot_with_remaining_returns_zero_for_expired_timer() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60), None);

        clock.advance(chrono::Duration::seconds(90));

        let Some((timer, remaining)) = mr(svc.snapshot_with_remaining(Selector::MostRecent)) else {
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
        svc.set(Duration::from_secs(600), None);

        clock.advance(chrono::Duration::seconds(100));
        svc.pause(Selector::MostRecent);
        // Remaining must stay frozen at 500s through any clock advance, and
        // the snapshot must report the paused state from the same instant.
        clock.advance(chrono::Duration::seconds(300));

        let Some((timer, remaining)) = mr(svc.snapshot_with_remaining(Selector::MostRecent)) else {
            panic!("expected Some for a paused timer");
        };
        assert!(timer.is_paused(), "snapshot must report paused");
        assert_eq!(remaining, Duration::from_secs(500));
    }

    // spec: voice-timers/legacy-state-file-survives-the-upgrade
    #[test]
    fn legacy_v1_bare_timer_file_migrates_to_single_element_collection() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());

        // Write the OLD bare-Timer shape directly (no envelope), as a
        // pre-multi-timer-core orchestrator would have.
        let legacy = Timer {
            id: Uuid::new_v4(),
            label: None,
            duration: Duration::from_secs(60),
            started_at: epoch(),
            paused_at: None,
            coexisted: false,
        };
        std::fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let svc = TimerService::new(&path, clock.clone());
        svc.load_from_disk();

        let snap = svc.snapshot();
        assert_eq!(
            snap.len(),
            1,
            "v1 file must migrate to a single-element collection"
        );
        assert_eq!(snap[0].id, legacy.id);

        // And it keeps counting down correctly post-migration.
        clock.advance(chrono::Duration::seconds(30));
        assert_eq!(
            mr(svc.remaining(Selector::MostRecent)),
            Some(Duration::from_secs(30))
        );
    }

    #[test]
    fn v2_envelope_roundtrip_with_labels_and_multiple_timers() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());

        let svc = TimerService::new(&path, clock.clone());
        svc.set(Duration::from_secs(600), Some("pasta".into()));
        svc.set(Duration::from_secs(1200), Some("oven".into()));
        svc.set(Duration::from_secs(300), None);
        assert_eq!(svc.snapshot().len(), 3);

        // The file on disk must be the v2 envelope shape.
        let raw = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(value["timers"].as_array().unwrap().len(), 3);

        drop(svc);
        let svc2 = TimerService::new(&path, clock.clone());
        svc2.load_from_disk();
        let snap = svc2.snapshot();
        assert_eq!(snap.len(), 3, "all timers must survive the v2 roundtrip");
        assert!(snap.iter().any(|t| t.label.as_deref() == Some("pasta")));
        assert!(snap.iter().any(|t| t.label.as_deref() == Some("oven")));
        assert!(snap.iter().any(|t| t.label.is_none()));
    }

    #[test]
    fn two_timers_survive_restart_group2_regression() {
        // This is the group-1 data-loss window: with the old skip-write
        // persistence, 2+ timers never hit disk and a restart lost them
        // all. Must pass once the versioned envelope lands.
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());

        let svc = TimerService::new(&path, clock.clone());
        let SetOutcome::Created(pasta) = svc.set(Duration::from_secs(600), Some("pasta".into()))
        else {
            panic!("expected Created");
        };
        let SetOutcome::Created(oven) = svc.set(Duration::from_secs(1200), Some("oven".into()))
        else {
            panic!("expected Created");
        };
        assert_eq!(svc.snapshot().len(), 2);

        drop(svc);
        let svc2 = TimerService::new(&path, clock);
        svc2.load_from_disk();
        let snap = svc2.snapshot();
        assert_eq!(snap.len(), 2, "both timers must be restored after restart");
        assert!(snap.iter().any(|t| t.id == pasta.id));
        assert!(snap.iter().any(|t| t.id == oven.id));
    }

    #[test]
    fn noop_selector_ops_do_not_rewrite_persistence_file() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(&path, clock);

        // No timers at all — file must not exist before or after.
        assert!(!path.exists());
        svc.extend(Duration::from_secs(60), Selector::MostRecent);
        svc.pause(Selector::MostRecent);
        svc.resume(Selector::MostRecent);
        svc.cancel(Selector::MostRecent);
        assert!(
            !path.exists(),
            "no-op selector ops on an empty collection must never create the persistence file"
        );

        // With one timer present, an op against an unmatched label must
        // not touch the file's contents.
        svc.set(Duration::from_secs(600), Some("pasta".into()));
        let before = std::fs::read(&path).unwrap();
        svc.extend(Duration::from_secs(60), Selector::Label("oven".into()));
        svc.pause(Selector::Label("oven".into()));
        svc.resume(Selector::Label("oven".into()));
        let after = std::fs::read(&path).unwrap();
        assert_eq!(
            before, after,
            "no-op ops against an unmatched selector must not rewrite the file"
        );
    }

    #[test]
    fn cancel_all_clears_every_timer() {
        let dir = TempDir::new().unwrap();
        let path = temp_path(&dir);
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(&path, clock.clone());
        svc.set(Duration::from_secs(60), None);
        svc.set(Duration::from_secs(300), None);
        assert_eq!(svc.snapshot().len(), 2);

        let cancelled = svc.cancel_all();
        assert_eq!(cancelled.len(), 2);
        assert_eq!(svc.snapshot(), Vec::new());
        assert!(
            !path.exists(),
            "cancel_all should remove the persistence file"
        );
    }

    #[tokio::test]
    async fn poller_emits_fire_event_through_channel() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = Arc::new(TimerService::new(temp_path(&dir), clock.clone()));
        // Pre-set an already-expired timer so the very first tick fires.
        svc.set(Duration::from_secs(1), None);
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

    #[tokio::test]
    async fn poller_forwards_both_same_tick_fire_events_in_order() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = Arc::new(TimerService::new(temp_path(&dir), clock.clone()));
        // Two timers expiring at the same instant, both already past due
        // before the poller's first tick — the whole batch must cross the
        // channel, in insertion order.
        svc.set(Duration::from_secs(1), Some("first".into()));
        svc.set(Duration::from_secs(1), Some("second".into()));
        clock.advance(chrono::Duration::seconds(2));

        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = spawn_poller(svc.clone(), tx);

        let ev1 = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("first event within 3s")
            .expect("channel must yield first event");
        let ev2 = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("second event within 3s")
            .expect("channel must yield second event");
        assert_eq!(ev1.timer.label.as_deref(), Some("first"));
        assert_eq!(ev2.timer.label.as_deref(), Some("second"));
        assert!(svc.snapshot().is_empty(), "both fired timers removed");

        handle.abort();
    }

    #[test]
    fn most_recent_ignores_pause_resume_started_at_shift() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        // A set first, B set later — B is "most recently set".
        svc.set(Duration::from_secs(600), Some("a".into()));
        clock.advance(chrono::Duration::seconds(10));
        svc.set(Duration::from_secs(600), Some("b".into()));
        // Pause A, wait long, resume — resume_at shifts A.started_at
        // forward past B's. MostRecent must STILL pick B.
        clock.advance(chrono::Duration::seconds(10));
        svc.pause(Selector::Label("a".into()));
        clock.advance(chrono::Duration::seconds(300));
        svc.resume(Selector::Label("a".into()));
        let Selected::One((t, _)) = svc.snapshot_with_remaining(Selector::MostRecent) else {
            panic!("expected One");
        };
        assert_eq!(
            t.label.as_deref(),
            Some("b"),
            "most-recently-SET timer must win regardless of pause/resume"
        );
    }

    #[test]
    fn duplicate_labels_select_ambiguous() {
        let dir = TempDir::new().unwrap();
        let clock = FixedClock::new(epoch());
        let svc = TimerService::new(temp_path(&dir), clock.clone());
        svc.set(Duration::from_secs(60), Some("pasta".into()));
        svc.set(Duration::from_secs(120), Some("Pasta".into()));
        match svc.cancel(Selector::Label("pasta".into())) {
            Selected::Ambiguous(c) => assert_eq!(c.len(), 2),
            other => panic!("expected Ambiguous with 2 candidates, got {other:?}"),
        }
        assert_eq!(
            svc.snapshot().len(),
            2,
            "ambiguous cancel must not cancel anything"
        );
    }
}
