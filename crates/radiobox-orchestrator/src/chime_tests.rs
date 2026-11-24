//! Unit tests for [`crate::chime`] (stub satellite + stub resolver).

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
    let sat_client =
        Arc::new(SatelliteClient::with_base_url(satellite_url).expect("build satellite client"));
    Arc::new(ChimeCoordinator::new(cfg, sat_client))
}

fn coord_config(satellite_url: String, resolver_url: String) -> Arc<Config> {
    Arc::new(Config {
        resolver_url,
        dry_run: false,
        // exercise the real client path
        tts_url: "http://127.0.0.1:1".to_string(),
        tts_timeout_secs: 5,
        timer_state_path: PathBuf::from("/tmp/radiobox-test-chime.json"),
        satellite_url,
        timers_enabled: true,
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        activations_dir: PathBuf::from("/tmp/radiobox-test-activations"),
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        wake_phrase_strip_regex: String::new(),
        preferences_path: PathBuf::from("/tmp/radiobox-test-preferences.json"),
        ..Config::test_default()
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
    coord.state.lock().unwrap().running = true;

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
    coord.state.lock().unwrap().running = false;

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

// --- multi-timer fire pipeline ---------------------------------------

fn timer(minutes: u64, coexisted: bool) -> Timer {
    Timer {
        id: Uuid::new_v4(),
        label: None,
        duration: Duration::from_secs(minutes * 60),
        started_at: chrono::Utc::now(),
        paused_at: None,
        coexisted,
    }
}

/// Recording stub on the announcement seam: every spoken text lands in
/// the shared call log, so its position vs chime/restore is asserted.
fn record_announcements(coord: &ChimeCoordinator, log: Arc<CallLog>) {
    coord.set_announcer(Arc::new(move |text: String| {
        let log = log.clone();
        Box::pin(async move { log.push(&format!("announce:{text}")) })
    }));
}

/// Stub satellite whose `/chime/start` rings until `/chime/stop`
/// arrives (like the real satellite), capped at 5 s so a bug can't hang.
/// `/chime/duck` mirrors the production pw-play backend: it has no live
/// volume, so a wake-duck ENDS the in-flight ring (chime_control.py
/// `attenuate_chime` → `stop_chime`) without being a user "stop".
async fn spawn_stoppable_satellite(log: Arc<CallLog>) -> (String, tokio::task::JoinHandle<()>) {
    let stop = Arc::new(tokio::sync::Notify::new());
    let (start_log, stop_log) = (log.clone(), log.clone());
    let (duck_log, restore_log) = (log.clone(), log.clone());
    let (start_n, stop_n, duck_n) = (stop.clone(), stop.clone(), stop.clone());
    let router = Router::new()
        .route(
            "/chime/start",
            post(move |Json(body): Json<Value>| {
                let (log, n) = (start_log.clone(), start_n.clone());
                async move {
                    let stopped = n.notified();
                    tokio::pin!(stopped);
                    stopped.as_mut().enable();
                    log.push(&format!(
                        "satellite/chime/start:{}",
                        body["wav_file"].as_str().unwrap_or("?")
                    ));
                    let _ = tokio::time::timeout(Duration::from_secs(5), stopped).await;
                    log.push("satellite/chime/start:done");
                    Json(json!({ "completed": false, "interrupted": true, "played_ms": 1 }))
                }
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let (log, n) = (stop_log.clone(), stop_n.clone());
                async move {
                    log.push("satellite/chime/stop");
                    n.notify_waiters();
                    Json(json!({ "stopped": true }))
                }
            }),
        )
        .route(
            "/chime/duck",
            post(move |Json(_): Json<Value>| {
                let (log, n) = (duck_log.clone(), duck_n.clone());
                async move {
                    log.push("satellite/chime/duck");
                    n.notify_waiters();
                    Json(json!({ "ducked": true }))
                }
            }),
        )
        .route(
            "/chime/restore",
            post(move || {
                let log = restore_log.clone();
                async move {
                    log.push("satellite/chime/restore");
                    Json(json!({ "restored": false }))
                }
            }),
        );
    spawn_test_server(router).await
}

fn count(events: &[String], label: &str) -> usize {
    events.iter().filter(|e| e.as_str() == label).count()
}

async fn wait_for_starts(log: &CallLog, n: usize) {
    let started = std::time::Instant::now();
    while count(&log.snapshot(), "satellite/chime/start:timer-fire.wav") < n {
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "ring {n} never started: {:?}",
            log.snapshot()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Duck/restore stay balanced: strictly alternating pairs, ending restored.
fn assert_duck_restore_balanced(events: &[String]) {
    let seq: Vec<&str> = events
        .iter()
        .filter_map(|e| {
            if e.starts_with("resolver/volume/duck") {
                Some("duck")
            } else if e == "resolver/volume/restore" {
                Some("restore")
            } else {
                None
            }
        })
        .collect();
    assert!(seq.len() % 2 == 0, "unbalanced duck/restore: {events:?}");
    for pair in seq.chunks(2) {
        assert_eq!(pair, ["duck", "restore"], "unbalanced: {events:?}");
    }
}

/// Test 1 + 3 + 6: two coexisting timers fire while the first rings —
/// both ring in order, each announces its own duration after its chime,
/// duck/restore balanced per ring. Red on the old ignore-second-fire
/// policy.
#[tokio::test]
async fn overlapping_fires_queue_and_both_ring_in_order() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 150).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);
    record_announcements(&coord, log.clone());

    coord.fire_timer(&timer(1, true));
    wait_for_starts(&log, 1).await;
    coord.fire_timer(&timer(2, true)); // arrives while ring 1 rings
    tokio::time::sleep(Duration::from_millis(20)).await;
    wait_until_idle(&coord, Duration::from_secs(5)).await;

    let ring = |n: u64| {
        vec![
            "resolver/volume/duck:delta_db=20".to_string(),
            "satellite/chime/start:timer-fire.wav".to_string(),
            "satellite/chime/start:done".to_string(),
            format!("announce:Your {n}-minute timer is done."),
            "resolver/volume/restore".to_string(),
        ]
    };
    let events = log.snapshot();
    assert_eq!(events, [ring(1), ring(2)].concat());
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

/// Test 3 (lone half): a timer that never coexisted stays chime-only —
/// the announcement seam receives nothing.
#[tokio::test]
async fn lone_timer_fire_is_chime_only() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 20).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);
    record_announcements(&coord, log.clone());

    coord.fire_timer(&timer(1, false));
    tokio::time::sleep(Duration::from_millis(20)).await;
    wait_until_idle(&coord, Duration::from_secs(5)).await;

    let events = log.snapshot();
    assert!(
        !events.iter().any(|e| e.starts_with("announce:")),
        "lone timer must not announce: {events:?}"
    );
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

/// Test 2 + 6: "stop" silences the current ring only; the queued ring
/// then rings; a second "stop" silences it and the queue is empty.
#[tokio::test]
async fn stop_silences_current_ring_then_queued_ring_rings() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stoppable_satellite(log.clone()).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);

    coord.fire_timer(&timer(1, false));
    coord.fire_timer(&timer(2, false));
    wait_for_starts(&log, 1).await;

    coord.silence().await;
    wait_for_starts(&log, 2).await;
    assert!(coord.is_active(), "ring 2 must be ringing after first stop");

    coord.silence().await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;

    let events = log.snapshot();
    assert_eq!(count(&events, "satellite/chime/stop"), 2, "{events:?}");
    assert_eq!(
        count(&events, "satellite/chime/start:timer-fire.wav"),
        2,
        "{events:?}"
    );
    let first_stop = events
        .iter()
        .position(|e| e == "satellite/chime/stop")
        .unwrap();
    let second_start = events
        .iter()
        .rposition(|e| e == "satellite/chime/start:timer-fire.wav")
        .unwrap();
    assert!(
        first_stop < second_start,
        "ring 2 starts after stop 1: {events:?}"
    );
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

/// Panic verb: `silence_all` drops queued fires — only one ring plays.
#[tokio::test]
async fn silence_all_drops_queued_fires() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stoppable_satellite(log.clone()).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);

    coord.fire_timer(&timer(1, true));
    coord.fire_timer(&timer(2, true));
    wait_for_starts(&log, 1).await;
    coord.silence_all().await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;

    let events = log.snapshot();
    assert_eq!(
        count(&events, "satellite/chime/start:timer-fire.wav"),
        1,
        "queued ring must be dropped: {events:?}"
    );
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

#[test]
fn is_ringing_tracks_only_the_ring_in_flight() {
    let coord = make_coord("http://127.0.0.1:1".into(), "http://127.0.0.1:1".into());
    let a = timer(1, true);
    let b = timer(2, true);
    {
        let mut st = coord.state.lock().unwrap();
        st.running = true;
        st.current = Some(Ring::for_timer(&a));
        st.queue.push_back(Ring::for_timer(&b));
    }
    assert!(coord.is_ringing(a.id));
    assert!(!coord.is_ringing(b.id), "queued is not ringing");
}

/// A ring the user silenced (bare "stop", starting or cancelling a timer)
/// does not announce: the user's own turn answers, and the announcement
/// would talk over its acknowledgement ("no extra phrase").
#[tokio::test]
async fn silenced_coexisted_ring_does_not_announce() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stoppable_satellite(log.clone()).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);
    record_announcements(&coord, log.clone());

    coord.fire_timer(&timer(1, true));
    wait_for_starts(&log, 1).await;
    coord.silence().await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;

    let events = log.snapshot();
    assert!(
        !events.iter().any(|e| e.starts_with("announce:")),
        "a silenced ring must not announce: {events:?}"
    );
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

/// Wake during a ring (pw-play backend: the wake-duck ENDS ring A).
/// While the listen window is open the worker holds: no announcement and
/// no next ring. The user's single "stop" then silences A only, and B
/// rings once the listen resolves.
#[tokio::test]
async fn wake_during_ring_holds_queue_until_listen_resolves() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stoppable_satellite(log.clone()).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);
    record_announcements(&coord, log.clone());

    coord.fire_timer(&timer(1, true)); // A
    coord.fire_timer(&timer(2, true)); // B, queued
    wait_for_starts(&log, 1).await;

    // /listening/start: hold, then the wake-duck kills A's pw-play.
    coord.hold_for_listen();
    assert!(coord.satellite_client.duck(20).await.unwrap());
    tokio::time::sleep(Duration::from_millis(150)).await;
    let events = log.snapshot();
    assert_eq!(
        count(&events, "satellite/chime/start:timer-fire.wav"),
        1,
        "B must not ring inside the listen window: {events:?}"
    );
    assert!(
        !events.iter().any(|e| e.starts_with("announce:")),
        "no announcement inside the listen window: {events:?}"
    );
    assert!(coord.is_active(), "stop is still claimed for the chime");

    // The resolved "stop" silences A, then /listen completes.
    coord.silence().await;
    coord.release_listen_hold();
    wait_for_starts(&log, 2).await;
    assert!(coord.is_active(), "B rings after one stop");
    coord.silence().await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;

    let events = log.snapshot();
    assert!(
        !events.iter().any(|e| e.starts_with("announce:")),
        "both rings were silenced by the user: {events:?}"
    );
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

/// A wake whose turn does not silence the ring (e.g. "what time is it"):
/// once the listen resolves, the held ring announces and B rings.
#[tokio::test]
async fn released_hold_announces_unsilenced_ring_then_rings_next() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stoppable_satellite(log.clone()).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);
    record_announcements(&coord, log.clone());

    coord.fire_timer(&timer(1, true));
    coord.fire_timer(&timer(2, false));
    wait_for_starts(&log, 1).await;
    coord.hold_for_listen();
    assert!(coord.satellite_client.duck(20).await.unwrap());
    tokio::time::sleep(Duration::from_millis(50)).await;
    coord.release_listen_hold();
    wait_for_starts(&log, 2).await;
    coord.silence().await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;

    let events = log.snapshot();
    let announce = events
        .iter()
        .position(|e| e == "announce:Your 1-minute timer is done.")
        .unwrap_or_else(|| panic!("A announces after the listen: {events:?}"));
    let second_start = events
        .iter()
        .rposition(|e| e == "satellite/chime/start:timer-fire.wav")
        .unwrap();
    assert!(announce < second_start, "{events:?}");
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

/// A listen that never resolves (no /listen, no /listening/cancel) cannot
/// wedge the queue: the hold expires after the listen watchdog.
#[tokio::test]
async fn listen_hold_expires_after_watchdog() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stoppable_satellite(log.clone()).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let mut cfg = (*coord_config(sat_url.clone(), res_url)).clone();
    cfg.listen_watchdog_ms = 100;
    let coord = Arc::new(ChimeCoordinator::new(
        Arc::new(cfg),
        Arc::new(SatelliteClient::with_base_url(sat_url).expect("satellite client")),
    ));

    coord.fire_timer(&timer(1, false));
    coord.fire_timer(&timer(2, false));
    wait_for_starts(&log, 1).await;
    coord.hold_for_listen();
    assert!(coord.satellite_client.duck(20).await.unwrap());
    wait_for_starts(&log, 2).await;
    coord.silence().await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;
    assert!(!coord.listen_held());

    sat_task.abort();
    res_task.abort();
}

/// A panicking announcer must not wedge the coordinator: the ring still
/// restores, `is_active()` clears, and the next fire rings.
#[tokio::test]
async fn announcer_panic_does_not_wedge_the_pipeline() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 20).await;
    let (res_url, res_task) = spawn_stub_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);
    coord.set_announcer(Arc::new(|_text: String| {
        Box::pin(async move { panic!("announcer blew up") })
    }));

    coord.fire_timer(&timer(1, true));
    tokio::time::sleep(Duration::from_millis(20)).await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;
    coord.fire_timer(&timer(2, false));
    tokio::time::sleep(Duration::from_millis(20)).await;
    wait_until_idle(&coord, Duration::from_secs(3)).await;

    let events = log.snapshot();
    assert_eq!(
        count(&events, "satellite/chime/start:timer-fire.wav"),
        2,
        "{events:?}"
    );
    assert_duck_restore_balanced(&events);

    sat_task.abort();
    res_task.abort();
}

/// Stub resolver standing in for live radio playing: records EVERY request
/// (method + path) so a pause, resume, stop or replay call would show up in
/// the log. There is no `contracts/resolver/volume*` case and the
/// coordinator discards the duck/restore body, so it answers a bare JSON
/// `null` rather than hand-typing a resolver response shape.
async fn spawn_playing_radio_resolver(log: Arc<CallLog>) -> (String, tokio::task::JoinHandle<()>) {
    let router = Router::new().fallback(move |req: axum::extract::Request| {
        let log = log.clone();
        async move {
            let path = req.uri().path().to_string();
            let line = if path == "/volume/duck" {
                let bytes = axum::body::to_bytes(req.into_body(), 64 * 1024)
                    .await
                    .unwrap_or_default();
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                format!("resolver{path}:delta_db={}", body["delta_db"].as_u64().unwrap_or(0))
            } else {
                format!("resolver{path}:{}", req.method())
            };
            log.push(&line);
            Json(Value::Null)
        }
    });
    spawn_test_server(router).await
}

/// The only resolver calls a ring may make: duck 20 dB, then restore.
/// Anything else (pause/resume/stop/play) would interrupt the radio.
fn assert_radio_only_ducked_and_restored(events: &[String]) {
    let resolver: Vec<&str> = events
        .iter()
        .map(String::as_str)
        .filter(|e| e.starts_with("resolver"))
        .collect();
    assert_eq!(
        resolver,
        ["resolver/volume/duck:delta_db=20", "resolver/volume/restore:POST"],
        "radio must only be ducked ~20 dB and restored, never paused/resumed: {events:?}"
    );
    let duck = events.iter().position(|e| e.starts_with("resolver/volume/duck")).unwrap();
    let chime = events
        .iter()
        .position(|e| e == "satellite/chime/start:timer-fire.wav")
        .expect("satellite must play the chime wav");
    let chime_end = events
        .iter()
        .position(|e| e == "satellite/chime/start:done")
        .expect("chime must end");
    let restore = events.iter().position(|e| e == "resolver/volume/restore:POST").unwrap();
    assert!(duck < chime, "duck precedes the chime: {events:?}");
    assert!(chime_end < restore, "restore follows the chime ending: {events:?}");
}

/// voice-timers: a timer fires while live radio plays and the chime runs
/// to completion — radio ducked 20 dB, the satellite asked to play
/// timer-fire.wav (which it routes to the chime sink, pinned on the satellite
/// side), volume restored, no pause/resume.
// spec: voice-timers/chime-fires-while-radio-is-playing
#[tokio::test]
async fn fire_over_playing_radio_ducks_and_restores_without_pausing_when_chime_completes() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stub_satellite(log.clone(), 50).await;
    let (res_url, res_task) = spawn_playing_radio_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);

    coord.fire();
    wait_for_starts(&log, 1).await;
    wait_until_idle(&coord, Duration::from_secs(5)).await;

    assert_radio_only_ducked_and_restored(&log.snapshot());
    sat_task.abort();
    res_task.abort();
}

/// Same, but the ring is acknowledged ("stop") mid-chime: the satellite
/// chime is stopped and the radio volume restored, still with no
/// pause/resume.
// spec: voice-timers/chime-fires-while-radio-is-playing
#[tokio::test]
async fn fire_over_playing_radio_restores_without_pausing_when_chime_acknowledged() {
    let log = Arc::new(CallLog::default());
    let (sat_url, sat_task) = spawn_stoppable_satellite(log.clone()).await;
    let (res_url, res_task) = spawn_playing_radio_resolver(log.clone()).await;
    let coord = make_coord(sat_url, res_url);

    coord.fire();
    wait_for_starts(&log, 1).await;
    coord.silence().await;
    wait_until_idle(&coord, Duration::from_secs(5)).await;

    let events = log.snapshot();
    assert_eq!(count(&events, "satellite/chime/stop"), 1, "{events:?}");
    assert_radio_only_ducked_and_restored(&events);
    sat_task.abort();
    res_task.abort();
}
