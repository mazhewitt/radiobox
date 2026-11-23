//! `audio-duck-on-wake`: a timer chime over a Tier 1 podcast, orchestrator
//! side. The chime pipeline is content-agnostic: whatever the resolver is
//! playing, a timer fire POSTs the same `/volume/duck` it sends for live
//! radio, holds while the chime rings, and POSTs `/volume/restore` only once
//! the chime has ended. It never pauses, seeks, stops or replays the content.
//! The resolver half (the podcast keeps playing quieter, its position
//! untouched, the volume restored) is proven against the fake mpv in
//! `resolver/tests/unit/playback-behaviour/duck-keeps-podcast-playing.test.ts`.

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

/// Resolver stub that is playing a Tier 1 podcast (`/state` answers the
/// on-demand contract) and logs every call as `"METHOD /path body"`.
async fn spawn_podcast_resolver(log: Log) -> TestServer {
    let router = Router::new().fallback(move |method: Method, uri: Uri, body: String| {
        let log = log.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("resolver {method} {path} {body}").trim_end().to_string());
            match path.as_str() {
                "/state" => (StatusCode::OK, Json(contract("state/playing-on-demand"))).into_response(),
                // The chime pipeline only logs the duck/restore results.
                "/volume/duck" | "/volume/restore" => (StatusCode::OK, Json(json!({}))).into_response(),
                _ => (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            }
        }
    });
    spawn_server(router).await
}

/// Satellite stub whose `/chime/start` rings until the test releases it,
/// so the test controls when the chime ends.
async fn spawn_satellite(log: Log, chime_end: Arc<Notify>) -> TestServer {
    let router = Router::new().fallback(move |uri: Uri, body: String| {
        let (log, chime_end) = (log.clone(), chime_end.clone());
        async move {
            let path = uri.path().to_string();
            if path != "/chime/start" {
                log.lock().unwrap().push(format!("satellite {path}"));
                return Json(json!({})).into_response();
            }
            let wav = serde_json::from_str::<Value>(&body).unwrap_or_default()["wav_file"]
                .as_str()
                .unwrap_or("?")
                .to_string();
            log.lock().unwrap().push(format!("satellite /chime/start {wav}"));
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

// spec: audio-duck-on-wake/chime-fires-while-a-podcast-is-playing
#[tokio::test]
async fn timer_fire_over_a_podcast_ducks_as_for_live_radio_and_restores_when_the_chime_ends() {
    let log: Log = Arc::default();
    let chime_end = Arc::new(Notify::new());
    let resolver = spawn_podcast_resolver(log.clone()).await;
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

    // A lone (non-coexisting) timer fires.
    coord.fire_timer(&Timer {
        id: Uuid::new_v4(),
        label: None,
        duration: Duration::from_secs(600),
        started_at: chrono::Utc::now(),
        paused_at: None,
        coexisted: false,
    });

    // While the chime rings: the podcast was ducked by -20 dB exactly as for
    // live radio, and nothing else reached the resolver (no restore yet, no
    // pause/seek/stop/play).
    wait_for(&log, "the chime to start", |e| e.iter().any(|l| l.starts_with("satellite /chime/start "))).await;
    assert_eq!(
        snapshot(&log),
        vec![
            r#"resolver POST /volume/duck {"delta_db":20}"#.to_string(),
            "satellite /chime/start timer-fire.wav".to_string(),
        ],
        "during the chime only the duck has reached the resolver"
    );

    // The chime ends: then, and only then, the original volume is restored.
    chime_end.notify_one();
    wait_for(&log, "the restore", |e| e.iter().any(|l| l.starts_with("resolver POST /volume/restore"))).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    while coord.is_active() {
        assert!(Instant::now() < deadline, "chime pipeline never went idle");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        snapshot(&log),
        vec![
            r#"resolver POST /volume/duck {"delta_db":20}"#.to_string(),
            "satellite /chime/start timer-fire.wav".to_string(),
            "satellite /chime/start done".to_string(),
            "resolver POST /volume/restore".to_string(),
        ],
        "a timer fire over a podcast is duck, chime, restore and nothing else"
    );
}
