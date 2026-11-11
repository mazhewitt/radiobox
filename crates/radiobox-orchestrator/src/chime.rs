//! Coordinator that owns the runtime state and side-effect sequence
//! around a firing timer chime.
//!
//! Lifecycle:
//!
//! 1. Timer fires (poller emits a `TimerFireEvent`)
//! 2. [`ChimeCoordinator::fire_timer`] queues a [`Ring`]. A single worker
//!    task drains the FIFO; per ring it
//!    - POSTs `/volume/duck` to the resolver (best-effort)
//!    - POSTs `/chime/start` to the satellite (blocks until the chime
//!      ends naturally, by 60s auto-silence, or via `/chime/stop`)
//!    - speaks the announcement ("your 10-minute timer is done") through
//!      the confirmation seam — only for a timer that coexisted with
//!      another; a lone timer stays chime-only
//!    - POSTs `/volume/restore` (best-effort), so duck/restore stay
//!      balanced per ring
//! 3. While anything rings or is queued, [`ChimeCoordinator::is_active`]
//!    is true and the pre-parser context override claims a bare `stop`
//!    for chime silence (see voice-timers Decision 4).
//! 4. [`ChimeCoordinator::silence`] POSTs `/chime/stop`, ending the
//!    current ring only; the next queued fire rings straight away.
//!    [`ChimeCoordinator::silence_all`] (panic verb) also drops the queue.
//!
//! Wake-word interaction (voice-timers spec — wake-word during chime
//! preserves chime audibility): the chime task does NOT pause itself on
//! wake-word detection; the user's "stop" utterance is what silences it,
//! routed via the pre-parser context override.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use tracing::warn;
use uuid::Uuid;

use crate::config::Config;
use crate::resolve;
use crate::satellite_client::SatelliteClient;
use crate::timer::Timer;

/// Default attenuation applied to the resolver while the chime plays.
/// Per design Decision 3, this is "clearly-audible-but-not-silent".
pub const DEFAULT_DUCK_DELTA_DB: u32 = 20;

/// Speaks a fire announcement ("your 10-minute timer is done") through the
/// confirmation seam. Best-effort: a failure must not break the pipeline.
pub type Announcer = Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// One queued ring: which timer (if known) and what to say after the chime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ring {
    pub timer_id: Option<Uuid>,
    pub announcement: Option<String>,
}

impl Ring {
    /// The ring for a fired timer. Only a timer that coexisted with another
    /// announces itself; a lone timer stays chime-only.
    pub fn for_timer(timer: &Timer) -> Self {
        Self {
            timer_id: Some(timer.id),
            announcement: crate::timer::fire_announcement(timer),
        }
    }
}

/// Ringing state: the ring in flight (if any) plus the FIFO of fires
/// waiting behind it. `running` is true while the worker task owns the
/// queue — from the first fire until the queue drains.
#[derive(Default)]
struct RingState {
    running: bool,
    current: Option<Ring>,
    /// The user silenced `current` (stop / start / cancel timer): it skips
    /// its announcement so nothing talks over the user's own turn.
    current_silenced: bool,
    queue: VecDeque<Ring>,
    /// A wake-driven listen window is open over a ring. The worker holds —
    /// no announcement, no next ring — until the listen resolves.
    listen_held: bool,
}

pub struct ChimeCoordinator {
    config: Arc<Config>,
    satellite_client: Arc<SatelliteClient>,
    state: Arc<Mutex<RingState>>,
    announcer: OnceLock<Announcer>,
    listen_released: tokio::sync::Notify,
}

impl ChimeCoordinator {
    pub fn new(config: Arc<Config>, satellite_client: Arc<SatelliteClient>) -> Self {
        Self {
            config,
            satellite_client,
            state: Arc::new(Mutex::new(RingState::default())),
            announcer: OnceLock::new(),
            listen_released: tokio::sync::Notify::new(),
        }
    }

    /// Poison-tolerant lock: a panic elsewhere must not wedge the chime.
    fn lock(&self) -> std::sync::MutexGuard<'_, RingState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Install the announcement seam (production: `dispatch_confirmation`).
    /// Without one, announcements are skipped (chime-only).
    pub fn set_announcer(&self, announcer: Announcer) {
        let _ = self.announcer.set(announcer);
    }

    /// Restore the chime sink to full volume after `/listen` resolves,
    /// when the caller has determined the sink was attenuated. Skips
    /// the POST when the chime is no longer active (it was silenced in
    /// the meantime, e.g. by a resolved `Stop` command). Best-effort:
    /// failures are logged but don't propagate.
    ///
    /// The caller — today [`crate::conversation::Conversation`] —
    /// owns the "was the sink ducked?" flag.
    pub async fn restore_chime_sink_if_active(&self) {
        if !self.is_active() {
            return;
        }
        if let Err(e) = self.satellite_client.restore().await {
            warn!(error = %e, "chime restore_chime_sink_if_active failed");
        }
    }

    /// Whether anything is ringing (or about to ring from the queue).
    /// Drives the pre-parser context override that claims bare `stop` for
    /// chime silence (voice-timers §4.6, Decision 4).
    pub fn is_active(&self) -> bool {
        self.lock().running
    }

    /// Whether `timer_id` is the timer whose ring is currently in flight.
    pub fn is_ringing(&self, timer_id: Uuid) -> bool {
        self.lock().current.as_ref().and_then(|r| r.timer_id) == Some(timer_id)
    }

    /// `/listening/start` during a ring: hold the worker so neither the
    /// announcement nor the next queued ring plays inside the listen
    /// window. On the pw-play backend the wake-duck ends the current ring,
    /// so without the hold B would start at full volume under the user's
    /// command and their "stop" would silence B instead of A. No-op when
    /// nothing rings.
    pub fn hold_for_listen(&self) {
        let mut st = self.lock();
        if st.running {
            st.listen_held = true;
        }
    }

    /// The listen resolved (`/listen` complete or `/listening/cancel`):
    /// let the worker continue. Called after the resolved command ran, so
    /// a "stop" has already marked the held ring silenced.
    pub fn release_listen_hold(&self) {
        self.lock().listen_held = false;
        self.listen_released.notify_waiters();
    }

    /// Whether a listen window currently holds the worker.
    pub fn listen_held(&self) -> bool {
        self.lock().listen_held
    }

    /// Wait out a listen hold. Backstop: the chime branch of
    /// `/listening/start` arms no watchdog, so a listen that never
    /// resolves expires after `listen_watchdog_ms` instead of wedging the
    /// queue.
    async fn wait_for_listen_release(&self) {
        let wait = async {
            loop {
                let released = self.listen_released.notified();
                tokio::pin!(released);
                released.as_mut().enable();
                if !self.lock().listen_held {
                    return;
                }
                released.await;
            }
        };
        let limit = std::time::Duration::from_millis(self.config.listen_watchdog_ms);
        if tokio::time::timeout(limit, wait).await.is_err() {
            warn!("chime listen hold expired without a resolved listen; continuing the queue");
            self.lock().listen_held = false;
        }
    }

    /// Fire an anonymous chime (no timer identity, no announcement).
    pub fn fire(self: &Arc<Self>) {
        self.enqueue(Ring::default());
    }

    /// Fire the chime for an expired timer.
    pub fn fire_timer(self: &Arc<Self>, timer: &Timer) {
        self.enqueue(Ring::for_timer(timer));
    }

    /// Queue a ring. A fire arriving while another rings waits its turn
    /// (voice-timers: overlapping fires queue, none is dropped). Returns
    /// immediately; the worker task runs duck → chime → announce → restore
    /// per ring.
    pub fn enqueue(self: &Arc<Self>, ring: Ring) {
        {
            let mut st = self.lock();
            st.queue.push_back(ring);
            if st.running {
                return;
            }
            st.running = true;
        }
        let me = self.clone();
        // Detached on purpose: the worker's lifetime is "until the queue
        // drains", and it clears `running` itself on that exit. It is
        // supervised from the inside instead of via a JoinHandle: each ring
        // runs in its own task whose panic is caught and logged here, and
        // all state access is poison-tolerant, so one bad ring can never
        // leave `running` stuck true (which would silence every later timer
        // and hijack every bare "stop").
        tokio::spawn(async move {
            loop {
                // A listen window opened over the previous ring (or its
                // announcement) holds the next ring back.
                me.wait_for_listen_release().await;
                let ring = {
                    let mut st = me.lock();
                    st.current_silenced = false;
                    match st.queue.pop_front() {
                        Some(r) => {
                            st.current = Some(r.clone());
                            r
                        }
                        None => {
                            st.current = None;
                            st.running = false;
                            st.listen_held = false;
                            return;
                        }
                    }
                };
                let worker = me.clone();
                let ring_task = tokio::spawn(async move { worker.run_fire_sequence(&ring).await });
                if let Err(e) = ring_task.await {
                    warn!(error = %e, "chime ring task failed; continuing with the next queued fire");
                }
            }
        });
    }

    /// Silence the current ring only. POSTs `/chime/stop` to the satellite;
    /// the next queued fire (if any) then rings straight away. Safe to call
    /// when nothing is ringing (no-op).
    ///
    /// The fire task running `chime_start` will then return early; the
    /// restore step still runs in that task, so callers don't need to
    /// duplicate it here.
    pub async fn silence(&self) {
        {
            let mut st = self.lock();
            if !st.running {
                return;
            }
            if st.current.is_some() {
                st.current_silenced = true;
            }
        }
        if let Err(e) = self.satellite_client.stop_chime().await {
            warn!(error = %e, "failed to silence chime via satellite /chime/stop");
        }
    }

    /// Panic-verb silence: drop every queued fire, then silence the current
    /// ring. Only `stop_everything` drains the queue.
    pub async fn silence_all(&self) {
        self.lock().queue.clear();
        self.silence().await;
    }

    async fn run_fire_sequence(&self, ring: &Ring) {
        // 1. Duck. Best-effort: a duck failure should NOT block the chime
        //    (the user still needs to hear the alarm). Logged and skipped.
        if let Err(e) = resolve::duck(&self.config, DEFAULT_DUCK_DELTA_DB).await {
            warn!(error = %e, "resolver duck failed; chime will play at full radio volume");
        }

        // 2. Start chime. Blocks until the WAV ends or auto-silence on
        //    the satellite or `/chime/stop` interrupts.
        match self
            .satellite_client
            .start_chime(&self.config.chime_file)
            .await
        {
            Ok(resp) => tracing::info!(
                completed = resp.completed,
                interrupted = resp.interrupted,
                played_ms = resp.played_ms,
                "chime playback ended"
            ),
            Err(e) => warn!(error = %e, "satellite /chime/start failed"),
        }

        // 3. Announce which timer fired — only for a timer that coexisted
        //    with another, and only once any wake-driven listen over this
        //    ring has resolved. A ring the user silenced does not announce:
        //    their own turn answers. Best-effort through the confirmation
        //    seam, in its own task so a panicking announcer can't skip the
        //    restore below.
        self.wait_for_listen_release().await;
        let silenced = self.lock().current_silenced;
        if let (Some(text), Some(announce), false) =
            (&ring.announcement, self.announcer.get(), silenced)
        {
            if let Err(e) = tokio::spawn(announce(text.clone())).await {
                warn!(error = %e, "timer fire announcement failed");
            }
        }

        // 4. Restore. Always attempted, even if duck or chime failed.
        if let Err(e) = resolve::restore(&self.config).await {
            warn!(
                error = %e,
                "resolver restore failed; audio may stay quieter than expected (recoverable via voice command)"
            );
        }
    }
}

#[cfg(test)]
#[path = "chime_tests.rs"]
mod tests;
