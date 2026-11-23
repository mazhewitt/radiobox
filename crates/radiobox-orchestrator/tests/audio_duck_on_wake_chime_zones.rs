//! `audio-duck-on-wake`: a timer chime over live radio, orchestrator half
//! only. The orchestrator is zone-blind: it never reads `/state` or the
//! zone, so this one test covers the orchestrator side of both the kitchen
//! and the living-room scenario. A timer fire POSTs `/volume/duck` (-20 dB)
//! to the resolver, rings the chime WAV through the satellite's
//! `/chime/start` with the WAV alone (no volume field, no `/chime/duck`),
//! and POSTs `/volume/restore` only once the chime has ended; it sends the
//! resolver nothing that could pause, seek, stop or replay the content.
//! The other halves are proven elsewhere: the resolver's kitchen duck in
//! `resolver/tests/unit/playback-behaviour/duck-keeps-live-radio-playing.test.ts`,
//! its living-room no-op in `resolver/tests/unit/playback-behaviour/core.test.ts`,
//! the satellite's chime sink in
//! `satellite/tests/test_audio_duck_on_wake_chime_sink.py` and the
//! WirePlumber kitchen pin in
//! `deploy/_lib/tests/test_audio_duck_on_wake_chime_kitchen_rule.py`.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::chime::ChimeCoordinator;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::satellite_client::SatelliteClient;
use radiobox_orchestrator::timer::Timer;
use serde_json::{json, Value};
use tokio::sync::Notify;
use uuid::Uuid;

type Log = Arc<Mutex<Vec<String>>>;

fn snapshot(log: &Log) -> Vec<String> {
    log.lock().unwrap().clone()
}

/// Resolver stub playing live radio (`/state` answers the live contract)
/// that logs every call as `"resolver METHOD /path body"`. The chime
/// pipeline parses the duck/restore answers as opaque JSON and only logs
/// them, so those answer an empty object: there is no generated
/// `/volume/*` contract to load (see the B081 lane report).
async fn spawn_live_resolver(log: Log) -> TestServer {
    let router = Router::new().fallback(move |method: Method, uri: Uri, body: String| {
        let log = log.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("resolver {method} {path} {body}").trim_end().to_string());
            match path.as_str() {
                "/state" => (StatusCode::OK, Json(contract("state/playing-live"))).into_response(),
                "/volume/duck" | "/volume/restore" => (StatusCode::OK, Json(json!({}))).into_response(),
                _ => (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            }
        }
    });
    spawn_server(router).await
}

/// Satellite stub whose `/chime/start` rings until the test releases it,
/// logging the request body so the test sees the WAV and any volume field.
async fn spawn_satellite(log: Log, chime_end: Arc<Notify>) -> TestServer {
    let router = Router::new().fallback(move |uri: Uri, body: String| {
        let (log, chime_end) = (log.clone(), chime_end.clone());
        async move {
            let path = uri.path().to_string();
            if path != "/chime/start" {
                log.lock().unwrap().push(format!("satellite {path}"));
                return Json(json!({})).into_response();
            }
            let request = serde_json::from_str::<Value>(&body).unwrap_or_default();
            log.lock().unwrap().push(format!("satellite /chime/start {request}"));
            chime_end.notified().await;
            log.lock().unwrap().push("satellite /chime/start done".to_string());
            Json(json!({ "completed": true, "interrupted": false, "played_ms": 3000 })).into_response()
        }
    });
    spawn_server(router).await
}

async fn wait_for(log: &Log, what: &str, pred: impl Fn(&[String]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pred(&snapshot(log)) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", snapshot(log));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Fire a lone timer over live radio, hold the chime until the test has
/// checked the mid-chime calls, then release it and return the full log.
async fn fire_over_live_radio() -> (Vec<String>, Vec<String>) {
    let log: Log = Arc::default();
    let chime_end = Arc::new(Notify::new());
    let resolver = spawn_live_resolver(log.clone()).await;
    let satellite = spawn_satellite(log.clone(), chime_end.clone()).await;
    let cfg = Arc::new(Config {
        resolver_url: resolver.base_url.clone(),
        satellite_url: satellite.base_url.clone(),
        dry_run: false,
        ..Config::test_default()
    });
    let sat_client =
        Arc::new(SatelliteClient::with_base_url(satellite.base_url.clone()).expect("satellite client"));
    let coord = Arc::new(ChimeCoordinator::new(cfg, sat_client));

    coord.fire_timer(&Timer {
        id: Uuid::new_v4(),
        label: None,
        duration: Duration::from_secs(600),
        started_at: chrono::Utc::now(),
        paused_at: None,
        coexisted: false,
    });

    wait_for(&log, "the chime to start", |e| e.iter().any(|l| l.starts_with("satellite /chime/start "))).await;
    let during = snapshot(&log);

    chime_end.notify_one();
    wait_for(&log, "the restore", |e| e.iter().any(|l| l.starts_with("resolver POST /volume/restore"))).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    while coord.is_active() {
        assert!(Instant::now() < deadline, "chime pipeline never went idle");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (during, snapshot(&log))
}

const DUCK: &str = r#"resolver POST /volume/duck {"delta_db":20}"#;
const CHIME: &str = r#"satellite /chime/start {"wav_file":"timer-fire.wav"}"#;

// spec: audio-duck-on-wake/chime-fires-while-live-radio-is-playing
// spec: audio-duck-on-wake/chime-fires-while-content-plays-in-the-living-room
#[tokio::test]
async fn timer_fire_ducks_rings_the_chime_wav_alone_then_restores_without_reading_the_zone() {
    let (during, all) = fire_over_live_radio().await;

    // While the chime rings: only the -20 dB duck has reached the resolver,
    // and the chime rings on the satellite's chime endpoint with the WAV
    // alone (no volume field, no `/chime/duck`): full chime volume.
    assert_eq!(during, vec![DUCK.to_string(), CHIME.to_string()], "mid-chime calls");

    // The chime ends: then, and only then, the original volume is restored.
    // Nothing else reaches the resolver: no `/state` or zone read (the duck
    // is sent whatever the zone; the resolver owns the gate), and nothing
    // that could pause, seek, stop or replay the content.
    assert_eq!(
        all,
        vec![
            DUCK.to_string(),
            CHIME.to_string(),
            "satellite /chime/start done".to_string(),
            "resolver POST /volume/restore".to_string(),
        ],
        "a timer fire is duck, chime, restore and nothing else"
    );
}
