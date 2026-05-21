//! Coordinator that owns the runtime state and side-effect sequence
//! around a firing timer chime.
//!
//! Lifecycle:
//!
//! 1. Timer fires (poller emits a `TimerFireEvent`)
//! 2. [`ChimeCoordinator::fire`] spawns a tokio task that
//!    - sets `is_active = true`
//!    - POSTs `/volume/duck` to the resolver (best-effort: log + continue
//!      on failure, see design Risks)
//!    - POSTs `/chime/start` to the satellite (this blocks until the
//!      chime ends, either naturally, by 60s auto-silence on the
//!      satellite, or via a parallel `/chime/stop`)
//!    - POSTs `/volume/restore` (best-effort)
//!    - clears `is_active = false`
//! 3. While `is_active`, [`ChimeCoordinator::is_active`] is true and the
//!    pre-parser context override claims a bare `stop` for chime silence
//!    (see voice-timers Decision 4).
//! 4. [`ChimeCoordinator::silence`] POSTs `/chime/stop` (which causes
//!    the in-flight `/chime/start` to return early); the spawned task
//!    then runs the restore step normally.
//!
//! Wake-word interaction (voice-timers spec — wake-word during chime
//! preserves chime audibility): the chime task does NOT pause itself on
//! wake-word detection; the user's "stop" utterance is what silences it,
//! routed via the pre-parser context override.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tracing::warn;

use crate::config::Config;
use crate::{resolve, satellite_client};

/// Default attenuation applied to the resolver while the chime plays.
/// Per design Decision 3, this is "clearly-audible-but-not-silent".
pub const DEFAULT_DUCK_DELTA_DB: u32 = 20;

pub struct ChimeCoordinator {
    config: Arc<Config>,
    is_active: Arc<AtomicBool>,
    /// True when `/listening/start` attenuated the chime sink for the
    /// current wake/listen turn (unified-barge-in). Cleared by
    /// `restore_after_listen` after the `/listen` pipeline resolves.
    ducked_for_listen: Arc<AtomicBool>,
}

impl ChimeCoordinator {
    pub fn new(config: Arc<Config>) -> Self {
        Self {
            config,
            is_active: Arc::new(AtomicBool::new(false)),
            ducked_for_listen: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Mark the chime sink as ducked for the current wake/listen turn.
    /// Called from `/listening/start` when [`Self::is_active`] is true.
    /// Returns the previous value, so a re-entrant call is a no-op.
    pub fn mark_ducked_for_listen(&self) -> bool {
        self.ducked_for_listen.swap(true, Ordering::AcqRel)
    }

    /// Whether the chime sink was attenuated for the current listen window.
    pub fn is_ducked_for_listen(&self) -> bool {
        self.ducked_for_listen.load(Ordering::Acquire)
    }

    /// Restore the chime sink to full volume after `/listen` resolves,
    /// UNLESS the chime has been silenced in the meantime by the chime
    /// context override (`playback_control(stop)` while a chime is active).
    /// Clears `ducked_for_listen` regardless. Best-effort: failures are
    /// logged but don't propagate — the chime will run to natural end
    /// (or auto-silence at 60s) at the attenuated volume.
    pub async fn restore_after_listen(&self) {
        if !self.ducked_for_listen.swap(false, Ordering::AcqRel) {
            return;
        }
        if !self.is_active() {
            // Chime was silenced (e.g. resolved `Stop` command silenced
            // it via the existing chime context override). Nothing to
            // restore — task 6.7.
            return;
        }
        if let Err(e) = crate::satellite_client::chime_restore(&self.config).await {
            warn!(error = %e, "chime restore-after-listen failed");
        }
    }

    /// Whether a chime is currently in flight. Drives the pre-parser
    /// context override that claims bare `stop` for chime silence
    /// (voice-timers §4.6, Decision 4).
    pub fn is_active(&self) -> bool {
        self.is_active.load(Ordering::Acquire)
    }

    /// Fire the chime. Spawns a tokio task that runs the duck → play →
    /// restore sequence. Returns immediately; the timer poller calls this
    /// from a background task and shouldn't block.
    pub fn fire(self: &Arc<Self>) {
        // Idempotency: if a chime is already active, ignore re-fires.
        if self
            .is_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            warn!("chime fire requested but a chime is already active; ignoring");
            return;
        }

        let me = self.clone();
        tokio::spawn(async move {
            me.run_fire_sequence().await;
            me.is_active.store(false, Ordering::Release);
        });
    }

    /// Silence an in-flight chime. POSTs `/chime/stop` to the satellite.
    /// Safe to call when no chime is active (no-op).
    ///
    /// The fire task running `chime_start` will then return early; the
    /// restore step still runs in that task, so callers don't need to
    /// duplicate it here.
    pub async fn silence(&self) {
        if !self.is_active.load(Ordering::Acquire) {
            return;
        }
        if let Err(e) = satellite_client::chime_stop(&self.config).await {
            warn!(error = %e, "failed to silence chime via satellite /chime/stop");
        }
    }

    async fn run_fire_sequence(&self) {
        // 1. Duck. Best-effort: a duck failure should NOT block the chime
        //    (the user still needs to hear the alarm). Logged and skipped.
        if let Err(e) = resolve::duck(&self.config, DEFAULT_DUCK_DELTA_DB).await {
            warn!(error = %e, "resolver duck failed; chime will play at full radio volume");
        }

        // 2. Start chime. Blocks until the WAV ends or auto-silence on
        //    the satellite or `/chime/stop` interrupts.
        match satellite_client::chime_start(&self.config, &self.config.chime_file).await {
            Ok(resp) => tracing::info!(
                completed = resp.completed,
                interrupted = resp.interrupted,
                played_ms = resp.played_ms,
                "chime playback ended"
            ),
            Err(e) => warn!(error = %e, "satellite /chime/start failed"),
        }

        // 3. Restore. Always attempted, even if duck or chime failed.
        if let Err(e) = resolve::restore(&self.config).await {
            warn!(
                error = %e,
                "resolver restore failed; audio may stay quieter than expected (recoverable via voice command)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;

    use axum::extract::State;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{json, Value};

    /// Records every relevant HTTP call to the stub satellite + stub
    /// resolver in arrival order.
    #[derive(Default)]
    struct CallLog {
        events: Mutex<Vec<String>>,
    }

    impl CallLog {
        fn push(&self, label: &str) {
            self.events.lock().unwrap().push(label.to_string());
        }
        fn snapshot(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }
    }

    async fn spawn_test_server(router: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.expect("serve");
        });
        (format!("http://{}", addr), task)
    }

    async fn spawn_stub_satellite(
        log: Arc<CallLog>,
        chime_play_ms: u64,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let chime_log = log.clone();
        let stop_log = log.clone();
        let router = Router::new()
            .route(
                "/chime/start",
                post(move |State(_): State<()>, Json(body): Json<Value>| {
                    let log = chime_log.clone();
                    async move {
                        log.push(&format!(
                            "satellite/chime/start:{}",
                            body["wav_file"].as_str().unwrap_or("?")
                        ));
                        tokio::time::sleep(Duration::from_millis(chime_play_ms)).await;
                        log.push("satellite/chime/start:done");
                        Json(json!({
                            "completed": true,
                            "interrupted": false,
                            "played_ms": chime_play_ms,
                        }))
                    }
                }),
            )
            .route(
                "/chime/stop",
                post(move |State(_): State<()>| {
                    let log = stop_log.clone();
                    async move {
                        log.push("satellite/chime/stop");
                        Json(json!({ "stopped": true }))
                    }
                }),
            )
            .with_state(());
        spawn_test_server(router).await
    }

    async fn spawn_stub_resolver(log: Arc<CallLog>) -> (String, tokio::task::JoinHandle<()>) {
        let duck_log = log.clone();
        let restore_log = log.clone();
        let router = Router::new()
            .route(
                "/volume/duck",
                post(move |State(_): State<()>, Json(body): Json<Value>| {
                    let log = duck_log.clone();
                    async move {
                        log.push(&format!(
                            "resolver/volume/duck:delta_db={}",
                            body["delta_db"].as_u64().unwrap_or(0)
                        ));
                        Json(json!({ "ducked": true }))
                    }
                }),
            )
            .route(
                "/volume/restore",
                post(move |State(_): State<()>| {
                    let log = restore_log.clone();
                    async move {
                        log.push("resolver/volume/restore");
                        Json(json!({ "restored": true }))
                    }
                }),
            )
            .with_state(());
        spawn_test_server(router).await
    }

    fn coord_config(satellite_url: String, resolver_url: String) -> Arc<Config> {
        Arc::new(Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url,
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false, // exercise the real client path
            tts_url: "http://127.0.0.1:1".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 5,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: PathBuf::from("/tmp/radiobox-test-chime.json"),
            satellite_url,
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: true,
            asr_url: "http://127.0.0.1:8645".to_string(),
            asr_timeout_ms: 500,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: PathBuf::from("/tmp/radiobox-test-activations"),
            activations_cap: 100,
            activations_max_wav_bytes: 400_000,
            wake_phrase_strip_regex: String::new(),
            preferences_path: PathBuf::from("/tmp/radiobox-test-preferences.json"),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
            listen_watchdog_ms: 20_000,
        })
    }

    /// Wait until the chime sequence finishes (`is_active` returns to false)
    /// or `timeout` elapses.
    async fn wait_until_idle(coord: &Arc<ChimeCoordinator>, timeout: Duration) {
        let started = std::time::Instant::now();
        while coord.is_active() {
            if started.elapsed() > timeout {
                panic!("chime sequence did not complete within {timeout:?}");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn fire_runs_duck_then_chime_then_restore_in_order() {
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 50).await;
        let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
        let cfg = coord_config(sat_url, res_url);

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        assert!(!coord.is_active());

        coord.fire();
        // is_active should flip on synchronously (or near-synchronously).
        // We don't assert true immediately because spawn ordering can race.

        wait_until_idle(&coord, Duration::from_secs(5)).await;

        let events = log.snapshot();
        let duck_idx = events
            .iter()
            .position(|e| e.starts_with("resolver/volume/duck"))
            .expect("duck must be called");
        let chime_idx = events
            .iter()
            .position(|e| e == "satellite/chime/start:timer-fire.wav")
            .expect("chime/start must be called with the configured wav");
        let restore_idx = events
            .iter()
            .position(|e| e == "resolver/volume/restore")
            .expect("restore must be called");

        assert!(duck_idx < chime_idx, "duck must precede chime: {events:?}");
        assert!(
            chime_idx < restore_idx,
            "restore must follow chime: {events:?}"
        );
        assert_eq!(
            events[duck_idx], "resolver/volume/duck:delta_db=20",
            "duck delta should be the default 20dB"
        );

        sat_task.abort();
        res_task.abort();
    }

    #[tokio::test]
    async fn silence_calls_satellite_chime_stop_when_active() {
        let log = Arc::new(CallLog::default());
        // Long chime so we can call silence() while it's mid-flight.
        let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 5_000).await;
        let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
        let cfg = coord_config(sat_url, res_url);

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        coord.fire();

        // Wait for the duck to land + the chime to start playing.
        let started = std::time::Instant::now();
        loop {
            if log
                .snapshot()
                .iter()
                .any(|e| e.starts_with("satellite/chime/start:timer-fire.wav"))
            {
                break;
            }
            if started.elapsed() > Duration::from_secs(2) {
                panic!("chime never started");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        coord.silence().await;

        // After silence, the events log must contain a chime/stop call.
        // (Our stub satellite still sleeps the full 5s on /chime/start,
        // since interrupting that requires real coordination on the
        // satellite side — out of scope for the orchestrator test.)
        let events = log.snapshot();
        assert!(
            events.iter().any(|e| e == "satellite/chime/stop"),
            "silence() must call satellite /chime/stop; events: {events:?}"
        );

        sat_task.abort();
        res_task.abort();
    }

    // --- unified-barge-in: wake-during-chime restore tests --------------

    async fn spawn_stub_satellite_with_duck_restore(
        log: Arc<CallLog>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let duck_log = log.clone();
        let restore_log = log.clone();
        let stop_log = log.clone();
        let router = Router::new()
            .route(
                "/chime/duck",
                post(move |State(_): State<()>, Json(body): Json<Value>| {
                    let log = duck_log.clone();
                    async move {
                        let delta = body["delta_db"].as_u64().unwrap_or(0);
                        log.push(&format!("satellite/chime/duck:delta_db={delta}"));
                        Json(json!({ "ducked": true, "delta_db": delta }))
                    }
                }),
            )
            .route(
                "/chime/restore",
                post(move |State(_): State<()>| {
                    let log = restore_log.clone();
                    async move {
                        log.push("satellite/chime/restore");
                        Json(json!({ "restored": true }))
                    }
                }),
            )
            .route(
                "/chime/stop",
                post(move |State(_): State<()>| {
                    let log = stop_log.clone();
                    async move {
                        log.push("satellite/chime/stop");
                        Json(json!({ "stopped": true }))
                    }
                }),
            )
            .with_state(());
        spawn_test_server(router).await
    }

    #[tokio::test]
    async fn restore_after_listen_calls_satellite_chime_restore_when_active_and_ducked() {
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite_with_duck_restore(log.clone()).await;
        let cfg = coord_config(sat_url, "http://127.0.0.1:1".to_string());

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        // Simulate /listening/start's chime-active branch having attenuated
        // the chime and the chime still being in flight.
        coord.is_active.store(true, Ordering::Release);
        coord.mark_ducked_for_listen();

        coord.restore_after_listen().await;

        let events = log.snapshot();
        assert!(
            events.iter().any(|e| e == "satellite/chime/restore"),
            "restore_after_listen() must POST satellite /chime/restore when ducked + active; events: {events:?}"
        );
        // ducked_for_listen flag must be cleared after restore.
        assert!(
            !coord.is_ducked_for_listen(),
            "ducked_for_listen must be cleared by restore_after_listen"
        );

        sat_task.abort();
    }

    #[tokio::test]
    async fn restore_after_listen_skips_chime_restore_when_chime_no_longer_active() {
        // Task 6.7: wake during chime + resolved Stop command silenced the
        // chime. The coordinator's is_active is now false (the chime task
        // returned). restore_after_listen MUST NOT POST /chime/restore.
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite_with_duck_restore(log.clone()).await;
        let cfg = coord_config(sat_url, "http://127.0.0.1:1".to_string());

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        // /listening/start attenuated, then the resolved command silenced
        // the chime before /listen completed (is_active flipped to false).
        coord.mark_ducked_for_listen();
        coord.is_active.store(false, Ordering::Release);

        coord.restore_after_listen().await;

        let events = log.snapshot();
        assert!(
            !events.iter().any(|e| e == "satellite/chime/restore"),
            "restore_after_listen() must NOT call /chime/restore when chime was silenced in the meantime; events: {events:?}"
        );
        assert!(
            !coord.is_ducked_for_listen(),
            "ducked_for_listen must still be cleared even when restore is skipped"
        );

        sat_task.abort();
    }

    #[tokio::test]
    async fn restore_after_listen_is_noop_when_not_previously_ducked() {
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite_with_duck_restore(log.clone()).await;
        let cfg = coord_config(sat_url, "http://127.0.0.1:1".to_string());

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        // No mark_ducked_for_listen() — listening/start did not duck.
        coord.is_active.store(true, Ordering::Release);

        coord.restore_after_listen().await;

        let events = log.snapshot();
        assert!(
            !events.iter().any(|e| e == "satellite/chime/restore"),
            "restore_after_listen() must NOT call /chime/restore when nothing was ducked; events: {events:?}"
        );

        sat_task.abort();
    }

    #[tokio::test]
    async fn mark_ducked_for_listen_is_idempotent() {
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite_with_duck_restore(log.clone()).await;
        let cfg = coord_config(sat_url, "http://127.0.0.1:1".to_string());

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        assert!(!coord.is_ducked_for_listen());
        assert_eq!(coord.mark_ducked_for_listen(), false);
        assert!(coord.is_ducked_for_listen());
        // Second call returns prior state (true), without changing it.
        assert_eq!(coord.mark_ducked_for_listen(), true);

        sat_task.abort();
    }

    #[tokio::test]
    async fn silence_when_not_active_is_a_noop() {
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 0).await;
        let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
        let cfg = coord_config(sat_url, res_url);

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        assert!(!coord.is_active());

        coord.silence().await;

        let events = log.snapshot();
        assert!(
            !events.iter().any(|e| e == "satellite/chime/stop"),
            "silence() must be a no-op when no chime is active"
        );

        sat_task.abort();
        res_task.abort();
    }

    #[tokio::test]
    async fn second_fire_while_active_is_ignored() {
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 200).await;
        let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
        let cfg = coord_config(sat_url, res_url);

        let coord = Arc::new(ChimeCoordinator::new(cfg));
        coord.fire();
        coord.fire(); // second fire while first is in flight: ignored
        wait_until_idle(&coord, Duration::from_secs(5)).await;

        let events = log.snapshot();
        let duck_count = events
            .iter()
            .filter(|e| e.starts_with("resolver/volume/duck"))
            .count();
        assert_eq!(duck_count, 1, "second fire must be ignored: {events:?}");

        sat_task.abort();
        res_task.abort();
    }
}
