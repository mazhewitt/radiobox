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
use crate::resolve;
use crate::satellite_client::SatelliteClient;

/// Default attenuation applied to the resolver while the chime plays.
/// Per design Decision 3, this is "clearly-audible-but-not-silent".
pub const DEFAULT_DUCK_DELTA_DB: u32 = 20;

pub struct ChimeCoordinator {
    config: Arc<Config>,
    satellite_client: Arc<SatelliteClient>,
    is_active: Arc<AtomicBool>,
}

impl ChimeCoordinator {
    pub fn new(config: Arc<Config>, satellite_client: Arc<SatelliteClient>) -> Self {
        Self {
            config,
            satellite_client,
            is_active: Arc::new(AtomicBool::new(false)),
        }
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
        if let Err(e) = self.satellite_client.stop_chime().await {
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

    /// Build a `ChimeCoordinator` whose `SatelliteClient` points at the
    /// supplied in-process stub URL. Mirrors the production wiring
    /// (`ServerState::new`) but with an explicit URL injection.
    fn make_coord(satellite_url: String, resolver_url: String) -> Arc<ChimeCoordinator> {
        let cfg = coord_config(satellite_url.clone(), resolver_url);
        let sat_client = Arc::new(
            SatelliteClient::with_base_url(satellite_url).expect("build satellite client"),
        );
        Arc::new(ChimeCoordinator::new(cfg, sat_client))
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
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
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
        let coord = make_coord(sat_url, res_url);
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
        let coord = make_coord(sat_url, res_url);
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
    async fn restore_after_listen_calls_satellite_chime_restore_when_active() {
        // Caller (today `Conversation`) determined the sink was ducked
        // and calls the flag-less restore. is_active gates the POST.
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite_with_duck_restore(log.clone()).await;
        let coord = make_coord(sat_url, "http://127.0.0.1:1".to_string());
        coord.is_active.store(true, Ordering::Release);

        coord.restore_chime_sink_if_active().await;

        let events = log.snapshot();
        assert!(
            events.iter().any(|e| e == "satellite/chime/restore"),
            "restore_chime_sink_if_active() must POST satellite /chime/restore when active; events: {events:?}"
        );

        sat_task.abort();
    }

    #[tokio::test]
    async fn restore_after_listen_skips_chime_restore_when_chime_no_longer_active() {
        // Wake during chime + resolved Stop command silenced the chime.
        // is_active is now false. The restore POST MUST be skipped.
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite_with_duck_restore(log.clone()).await;
        let coord = make_coord(sat_url, "http://127.0.0.1:1".to_string());
        coord.is_active.store(false, Ordering::Release);

        coord.restore_chime_sink_if_active().await;

        let events = log.snapshot();
        assert!(
            !events.iter().any(|e| e == "satellite/chime/restore"),
            "restore_chime_sink_if_active() must NOT call /chime/restore when chime was silenced in the meantime; events: {events:?}"
        );

        sat_task.abort();
    }

    #[tokio::test]
    async fn silence_when_not_active_is_a_noop() {
        let log = Arc::new(CallLog::default());
        let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 0).await;
        let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
        let coord = make_coord(sat_url, res_url);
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
        let coord = make_coord(sat_url, res_url);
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
