//! `audio-duck-on-wake`: a failed `/volume/restore` after a timer chime
//! never changes the chime's outcome.
//!
//! Own test binary because it installs the process-global tracing
//! subscriber to capture the WARN line.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::chime::ChimeCoordinator;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::satellite_client::SatelliteClient;
use serde_json::json;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Resolver stub: the duck succeeds (an empty object: the chime pipeline
/// parses it as opaque JSON and only logs it, and there is no generated
/// `/volume/*` contract), the restore fails with the resolver's real
/// upstream-error body, as if the resolver had failed mid-chime.
async fn spawn_resolver(calls: Arc<Mutex<Vec<String>>>) -> TestServer {
    let router = Router::new().fallback(move |uri: Uri| {
        let calls = calls.clone();
        async move {
            let path = uri.path().to_string();
            calls.lock().unwrap().push(path.clone());
            match path.as_str() {
                "/volume/duck" => (StatusCode::OK, Json(json!({}))).into_response(),
                _ => (StatusCode::BAD_GATEWAY, Json(contract("errors/upstream_bad"))).into_response(),
            }
        }
    });
    spawn_server(router).await
}

async fn spawn_satellite() -> TestServer {
    let router = Router::new().fallback(|| async {
        Json(json!({ "completed": true, "interrupted": false, "played_ms": 3000 }))
    });
    spawn_server(router).await
}

// spec: audio-duck-on-wake/restore-volume-failure-does-not-change-chime-outcome
#[tokio::test]
async fn restore_failure_after_a_completed_chime_only_warns() {
    let capture = Capture::default();
    tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .init();

    let calls = Arc::new(Mutex::new(Vec::new()));
    let resolver = spawn_resolver(calls.clone()).await;
    let satellite = spawn_satellite().await;
    let cfg = Arc::new(Config {
        resolver_url: resolver.base_url.clone(),
        satellite_url: satellite.base_url.clone(),
        dry_run: false,
        ..Config::test_default()
    });
    let sat_client =
        Arc::new(SatelliteClient::with_base_url(satellite.base_url.clone()).expect("satellite client"));
    let coord = Arc::new(ChimeCoordinator::new(cfg, sat_client));

    coord.fire();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(calls.lock().unwrap().iter().any(|p| p == "/volume/restore") && !coord.is_active()) {
        assert!(Instant::now() < deadline, "chime pipeline never finished: {:?}", calls.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let logs = capture.text();

    // The duck succeeded: no duck warning.
    assert!(!logs.contains("resolver duck failed"), "duck must have succeeded:\n{logs}");
    assert_eq!(*calls.lock().unwrap(), vec!["/volume/duck", "/volume/restore"]);

    // The chime is reported completed, unchanged by the restore failure.
    assert!(
        logs.lines().any(|l| l.contains(" INFO ") && l.contains("chime playback ended") && l.contains("completed=true")),
        "chime completion not logged:\n{logs}"
    );

    // The restore failure is a WARN that tells the user's state: audio is
    // quieter than expected, recoverable by voice.
    let warns: Vec<&str> = logs
        .lines()
        .filter(|l| l.contains(" WARN ") && l.contains("resolver restore failed"))
        .collect();
    assert_eq!(warns.len(), 1, "one restore WARN expected:\n{logs}");
    assert!(
        warns[0].contains("quieter than expected") && warns[0].contains("recoverable via voice command"),
        "WARN names the user-visible state: {}",
        warns[0]
    );

    // Nothing propagates: the pipeline is idle and the next fire still rings.
    assert!(!coord.is_active());
    coord.fire();
    let deadline = Instant::now() + Duration::from_secs(5);
    while calls.lock().unwrap().len() < 4 || coord.is_active() {
        assert!(Instant::now() < deadline, "second fire never ran: {:?}", calls.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
