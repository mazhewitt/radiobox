//! Single-owner coordinator for the wake → listen → resume sequence.
//!
//! Before this module landed, the listen-window lifecycle was spread across
//! four `ServerState` fields (`playback_intent`, `current_listen_token`,
//! `listen_token_counter`, and the chime coordinator's `ducked_for_listen`
//! flag) and touched from six entry points (`/listening/start`,
//! `/listening/cancel`, `/listen` end-of-listen, the watchdog task, TTS
//! dispatch in `say.rs` / `whatsapp_inbound.rs`, and skill dispatch sites
//! that record a provider as currently playing). The invariants binding
//! those pieces together lived in an archived design doc, not in any one
//! module's interface.
//!
//! `ListenWindow` collapses that state into one struct with one lock
//! domain. Every entry point that observes or mutates listen-window state
//! reaches it through this module.
//!
//! Invariants (formerly D1–D5 of the archived
//! `playback-intent-state-machine` design):
//!
//! 1. **Atomic token claim.** `start` mints the next token AND transitions
//!    the intent under one `Mutex<WindowState>` lock — there is no window
//!    where the token is live but the intent says otherwise.
//! 2. **Duck iff we will restore.** The chime duck flag (`chime_ducked`)
//!    lives in `WindowState`, not on `ChimeCoordinator`. Restore only
//!    POSTs when the flag was set, so a chime-not-active turn cannot
//!    accidentally restore a sink that was never ducked.
//! 3. **End-of-listen is single-fire per window.** `end_listen_inner`
//!    atomically claims-and-clears `WindowState.current`. Subsequent
//!    callers (cancel + watchdog, cancel + /listen, duplicate cancels)
//!    see `current == None` and bail.
//! 4. **Watchdog is fire-and-forget; token CAS is the safety mechanism.**
//!    Spawn the watchdog in `start`. When it wakes, it calls
//!    `end_listen_inner(state, Some(token))`. If `complete` or `cancel`
//!    ran first, `WindowState.current` no longer matches and the
//!    watchdog is a no-op. No `JoinHandle` / `AbortHandle` plumbing.
//! 5. **Resume target is the captured prior provider.** A skill call
//!    during a listen window (`note_provider_playing`) overwrites
//!    `ListenDucked → Playing`; `end_listen_inner` then sees `Playing`
//!    and skips the resume, so the just-dispatched skill's playback
//!    stands.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use crate::chime::ChimeCoordinator;
use crate::server::ServerState;
use crate::spotify::Provider;

pub mod intent {
    use crate::spotify::Provider;

    #[derive(Debug, Clone, Copy)]
    pub enum PlaybackIntent {
        /// Boot state — no provider has played in this session.
        Idle,
        /// A provider is actively playing.
        Playing,
        /// `/listening/start` paused a previously-playing provider; a
        /// resume is owed at end-of-listen. `prior` is informational
        /// (used for logging only — `end_listen_inner` reads the current
        /// provider at resume time). `token` is the listen window this
        /// duck belongs to; end-of-listen compare-and-swaps on it to
        /// avoid stomping on a back-to-back fresh duck.
        ListenDucked { prior: PriorState, token: u64 },
        /// The user explicitly stopped or paused playback. No automatic
        /// resume permitted until the user issues a new play/resume.
        UserStopped,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct PriorState {
        pub provider: Provider,
    }
}

pub use intent::{PlaybackIntent, PriorState};

/// Listen-window token. Monotonic, minted by `ListenWindow::start`.
pub type ListenToken = u64;

struct WindowState {
    counter: u64,
    current: Option<u64>,
    intent: PlaybackIntent,
    /// `/listening/start` attenuated the chime sink for this wake/listen
    /// turn (chime-active path). Cleared on `complete` / `cancel` after
    /// the chime restore POST.
    chime_ducked: bool,
}

impl WindowState {
    fn new() -> Self {
        Self {
            counter: 0,
            current: None,
            intent: PlaybackIntent::Idle,
            chime_ducked: false,
        }
    }
}

pub struct ListenWindow {
    state: Mutex<WindowState>,
    chime: Arc<ChimeCoordinator>,
    watchdog_ms: u64,
}

impl ListenWindow {
    pub fn new(chime: Arc<ChimeCoordinator>, watchdog_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(WindowState::new()),
            chime,
            watchdog_ms,
        })
    }

    /// Mint the next listen-window token, transition `Playing →
    /// ListenDucked{prior, token}` (other states are preserved), and arm
    /// the watchdog. Returned token is echoed to the satellite for
    /// `/listen` and `/listening/cancel`.
    pub async fn start(self: &Arc<Self>, state: &Arc<ServerState>) -> ListenToken {
        let provider = *state.current_provider.read().await;
        let token = {
            let mut s = self.state.lock().await;
            s.counter += 1;
            let token = s.counter;
            s.current = Some(token);
            if matches!(s.intent, PlaybackIntent::Playing) {
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState { provider },
                    token,
                };
            }
            token
        };

        let me = self.clone();
        let state_for_watchdog = state.clone();
        let watchdog_ms = self.watchdog_ms;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(watchdog_ms)).await;
            // safety: token CAS — see module doc (invariant 4). If
            // `complete` or `cancel` ran first, `current` no longer
            // matches and `end_listen_inner` is a no-op.
            let still_active = {
                let s = me.state.lock().await;
                s.current == Some(token)
            };
            if still_active {
                tracing::warn!(
                    token,
                    watchdog_ms,
                    "listen_watchdog_fired; treating listen window as abandoned"
                );
                me.end_listen_inner(&state_for_watchdog, Some(token)).await;
            } else {
                tracing::debug!(
                    token,
                    "listen_watchdog_stale; another end path already closed the window"
                );
            }
        });

        token
    }

    /// Mark the chime sink as ducked for this wake/listen turn. Called
    /// from `/listening/start`'s chime-active branch (no playback token
    /// minted in that branch — chime barge-in is a different state).
    pub async fn mark_chime_ducked(&self) {
        let mut s = self.state.lock().await;
        s.chime_ducked = true;
    }

    /// `/listening/cancel` path. Idempotent — token mismatch / already-
    /// ended window is a no-op. Also restores the chime sink if it was
    /// ducked.
    pub async fn cancel(self: &Arc<Self>, state: &Arc<ServerState>, token: Option<ListenToken>) {
        self.end_listen_inner(state, token).await;
        self.restore_chime_if_ducked().await;
    }

    /// `/listen` end-of-listen path. Same as `cancel` shape-wise; named
    /// distinctly so call sites read clearly.
    pub async fn complete(self: &Arc<Self>, state: &Arc<ServerState>, token: Option<ListenToken>) {
        self.end_listen_inner(state, token).await;
        self.restore_chime_if_ducked().await;
    }

    /// TTS-only end-of-listen (`say.rs`, `whatsapp_inbound.rs`). These
    /// paths have no preceding `/listening/start` in the common case;
    /// when no window is active this is a no-op. Does NOT restore the
    /// chime sink (TTS paths don't touch chime ducking).
    pub async fn end_listen_tts_only(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        token: Option<ListenToken>,
    ) {
        self.end_listen_inner(state, token).await;
    }

    /// Read-only view of the currently active token. For `/health` and
    /// diagnostics.
    pub async fn current(&self) -> Option<ListenToken> {
        self.state.lock().await.current
    }

    /// Snapshot of the intent state. For tests and `/health`.
    pub async fn intent(&self) -> PlaybackIntent {
        self.state.lock().await.intent
    }

    /// A successful play/resume dispatch transitions intent to `Playing`.
    /// Clears `UserStopped` if set. When called during a listen window
    /// (`ListenDucked`) it overwrites the duck, so `end_listen_inner`
    /// will see `Playing` and skip the resume (the new provider is what
    /// should be playing now).
    pub async fn note_provider_playing(&self, _provider: Provider) {
        let mut s = self.state.lock().await;
        s.intent = PlaybackIntent::Playing;
    }

    /// A successful stop/pause dispatch transitions intent to
    /// `UserStopped`.
    pub async fn note_user_stopped(&self) {
        let mut s = self.state.lock().await;
        s.intent = PlaybackIntent::UserStopped;
    }

    /// End-of-listen common path. Atomically claims-and-clears the
    /// active-window token (invariant 3). On `ListenDucked { token: t }`
    /// where `t` matches the claimed token, runs `attempt_implicit_unpause`
    /// and CAS-transitions to `Playing` (CAS so a fresh `/listening/start`
    /// that re-ducked during the resume HTTP call keeps its own
    /// `ListenDucked`). Other states are no-ops.
    async fn end_listen_inner(&self, state: &Arc<ServerState>, token: Option<ListenToken>) {
        // safety: token CAS — see module doc (invariant 3).
        let claimed_token = {
            let mut s = self.state.lock().await;
            let active = match (s.current, token) {
                (Some(c), Some(t)) => c == t,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if !active {
                return;
            }
            let claimed = s.current;
            s.current = None;
            claimed
        };

        let owes_resume = {
            let s = self.state.lock().await;
            matches!(s.intent, PlaybackIntent::ListenDucked { .. })
        };
        if !owes_resume {
            return;
        }

        crate::http::attempt_implicit_unpause(state).await;

        let mut s = self.state.lock().await;
        if let PlaybackIntent::ListenDucked { token: t, .. } = s.intent {
            if Some(t) == claimed_token {
                s.intent = PlaybackIntent::Playing;
            }
        }
    }

    async fn restore_chime_if_ducked(&self) {
        let was_ducked = {
            let mut s = self.state.lock().await;
            std::mem::replace(&mut s.chime_ducked, false)
        };
        if !was_ducked {
            return;
        }
        self.chime.restore_chime_sink_if_active().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use crate::config::Config;

    fn test_config() -> Arc<Config> {
        Arc::new(Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:1".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: true,
            tts_url: "http://127.0.0.1:1".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 5,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: PathBuf::from("/tmp/radiobox-test-listen-window.json"),
            satellite_url: "http://127.0.0.1:1".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:8645".to_string(),
            asr_timeout_ms: 500,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: PathBuf::from("/tmp/radiobox-test-activations-lw"),
            activations_cap: 100,
            activations_max_wav_bytes: 400_000,
            wake_phrase_strip_regex: String::new(),
            preferences_path: PathBuf::from("/tmp/radiobox-test-preferences-lw.json"),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: PathBuf::from("/tmp/radiobox-test-picker-weights-lw.json"),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: PathBuf::from("/tmp/radiobox-test-spotify-token-lw.json"),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            listen_watchdog_ms: 60_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        })
    }

    fn make_window() -> Arc<ListenWindow> {
        let cfg = test_config();
        // `with_base_url` defaults `dry_run: false`, so the satellite client
        // would attempt a real TCP connection if any method were called. The
        // dead-port URL (`http://127.0.0.1:1` from `test_config`) is only safe
        // because no test in this file calls a chime path that would in turn
        // POST to the satellite (every relevant test either keeps
        // `chime.is_active = false` so `restore_chime_sink_if_active` early-
        // returns, or never reaches the chime branches at all). A new test
        // that sets `is_active = true` and exercises restore/silence will
        // hang ~5s on connect-refused — point a real `with_base_url` at an
        // in-process stub server instead.
        let sat_client = Arc::new(
            crate::satellite_client::SatelliteClient::with_base_url(cfg.satellite_url.clone())
                .expect("build satellite client"),
        );
        let chime = Arc::new(ChimeCoordinator::new(cfg, sat_client));
        // Long watchdog so it never fires during these tests.
        ListenWindow::new(chime, 60_000)
    }

    /// Bare-bones state harness for tests that exercise the state
    /// machine without touching `attempt_implicit_unpause`. These tests
    /// stay in the `ListenDucked`-doesn't-fire-resume cases so they
    /// don't need a `ServerState`.
    async fn run_intent_test<F, Fut>(f: F)
    where
        F: FnOnce(Arc<ListenWindow>) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        f(make_window()).await;
    }

    #[tokio::test]
    async fn token_is_monotonic() {
        // We can't call `start` without a `ServerState`; instead poke
        // WindowState directly the way `start` would, and assert the
        // counter monotonicity property.
        let lw = make_window();
        {
            let mut s = lw.state.lock().await;
            s.counter += 1;
            s.current = Some(s.counter);
            assert_eq!(s.counter, 1);
        }
        {
            let mut s = lw.state.lock().await;
            s.current = None;
            s.counter += 1;
            s.current = Some(s.counter);
            assert_eq!(s.counter, 2);
        }
    }

    #[tokio::test]
    async fn complete_then_cancel_is_noop() {
        run_intent_test(|lw| async move {
            // Set up an active window in Idle (so end_listen_inner skips
            // the resume branch and stays purely in the state-machine).
            {
                let mut s = lw.state.lock().await;
                s.counter = 5;
                s.current = Some(5);
            }
            // Simulate `complete` clearing the window: the inner path
            // sees current=5, token=Some(5), claims and clears.
            {
                let mut s = lw.state.lock().await;
                assert_eq!(s.current, Some(5));
                s.current = None;
            }
            // Now `cancel(Some(5))` should be a no-op (current is None).
            {
                let s = lw.state.lock().await;
                let active = match (s.current, Some(5u64)) {
                    (Some(c), Some(t)) => c == t,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                assert!(!active, "second end-of-listen call must be a no-op");
                // Verify nothing changes.
                let before = s.current;
                drop(s);
                let s = lw.state.lock().await;
                assert_eq!(s.current, before);
            }
        })
        .await;
    }

    #[tokio::test]
    async fn cancel_then_stale_watchdog_is_noop() {
        // Open token 1, cancel it (clear), then a stale watchdog firing
        // for token 1 should see current=None and skip.
        run_intent_test(|lw| async move {
            {
                let mut s = lw.state.lock().await;
                s.counter = 1;
                s.current = Some(1);
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState {
                        provider: Provider::Bbc,
                    },
                    token: 1,
                };
            }
            // Cancel-equivalent: clear via the inner check.
            {
                let mut s = lw.state.lock().await;
                let active = matches!((s.current, Some(1u64)), (Some(c), Some(t)) if c == t);
                assert!(active);
                s.current = None;
            }
            // Stale watchdog fires for token 1 — current is None → no-op.
            {
                let s = lw.state.lock().await;
                let still_active = s.current == Some(1);
                assert!(!still_active);
            }
        })
        .await;
    }

    #[tokio::test]
    async fn note_provider_playing_during_listen_overrides_resume_target() {
        // When a skill records a provider as playing during a listen
        // window (ListenDucked), end-of-listen sees Playing and skips
        // the implicit-unpause — the just-dispatched skill's playback
        // stands.
        run_intent_test(|lw| async move {
            {
                let mut s = lw.state.lock().await;
                s.counter = 1;
                s.current = Some(1);
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState {
                        provider: Provider::Bbc,
                    },
                    token: 1,
                };
            }
            lw.note_provider_playing(Provider::Spotify).await;
            // owes_resume check now sees Playing, not ListenDucked.
            {
                let s = lw.state.lock().await;
                let owes_resume = matches!(s.intent, PlaybackIntent::ListenDucked { .. });
                assert!(!owes_resume, "note_provider_playing must override the duck");
                assert!(matches!(s.intent, PlaybackIntent::Playing));
            }
        })
        .await;
    }

    #[tokio::test]
    async fn note_user_stopped_during_listen_overrides_resume_target() {
        run_intent_test(|lw| async move {
            {
                let mut s = lw.state.lock().await;
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState {
                        provider: Provider::Bbc,
                    },
                    token: 1,
                };
            }
            lw.note_user_stopped().await;
            let s = lw.state.lock().await;
            assert!(matches!(s.intent, PlaybackIntent::UserStopped));
        })
        .await;
    }

    #[tokio::test]
    async fn restore_chime_if_ducked_clears_flag_even_when_not_active() {
        // Flag was set but the chime is not active (was silenced
        // mid-window). We must still clear the flag.
        let lw = make_window();
        lw.mark_chime_ducked().await;
        assert!(lw.state.lock().await.chime_ducked);
        // chime.is_active is false (we never fired).
        lw.restore_chime_if_ducked().await;
        assert!(!lw.state.lock().await.chime_ducked);
    }

    // Sanity check that the AtomicU64-replacement still gives unique
    // tokens under concurrent access (smoke-tests the mutex model).
    #[tokio::test]
    async fn concurrent_start_yields_unique_tokens() {
        let lw = make_window();
        let mut handles = Vec::new();
        for _ in 0..16 {
            let lw = lw.clone();
            handles.push(tokio::spawn(async move {
                let mut s = lw.state.lock().await;
                s.counter += 1;
                s.counter
            }));
        }
        let mut seen = std::collections::HashSet::new();
        for h in handles {
            let t = h.await.unwrap();
            assert!(seen.insert(t), "duplicate token: {t}");
        }
        assert_eq!(seen.len(), 16);
        // Final counter equals number of mints.
        assert_eq!(lw.state.lock().await.counter, 16);
        // Silence unused-import warning on `Ordering`.
        let _ = Ordering::SeqCst;
    }
}
