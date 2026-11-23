//! `spotify-speaker-reclaim`: a listening-start duck whose Spotify `pause`
//! fails with `DeviceNotFound` is logged and capture continues, but it never
//! triggers a reclaim (no reclaim sentinel) nor a librespot restart (no
//! force-stop sentinel, no transfer / play call).
//!
//! Own test binary because it installs the process-global tracing
//! subscriber to capture the WARN line.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        let buf = self.0.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&buf).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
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

/// Spotify accounts + Web API mock: the token refresh works, the duck
/// `pause` answers 404 (→ `DeviceNotFound`), and any reclaim-side call
/// (device lookup, transfer, play) is expected never to happen.
async fn spawn_spotify_pause_device_not_found() -> MockServer {
    let spotify = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer",
        })))
        .mount(&spotify)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(404).set_body_string("Device not found"))
        .expect(1)
        .mount(&spotify)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&spotify)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&spotify)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "devices": [] })))
        .expect(0)
        .mount(&spotify)
        .await;
    spotify
}

fn write_dummy_token(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let p = dir.path().join("spotify-token.json");
    std::fs::write(
        &p,
        json!({
            "refresh_token": "dummy-refresh-token",
            "client_id": "dummy-client-id",
            "obtained_at": 0,
            "scopes": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
        })
        .to_string(),
    )
    .unwrap();
    p
}

// spec: spotify-speaker-reclaim/background-ducking-failure-does-not-trigger-reclaim
#[tokio::test]
async fn listening_start_duck_pause_device_not_found_logs_and_continues_without_reclaim() {
    let logs = Capture::default();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .finish(),
    )
    .expect("the only subscriber in this binary");

    // Resolver stub: nothing on the Spotify duck path needs it (the zone
    // read falls back to kitchen on a 404).
    let resolver = spawn_server(Router::new().fallback(|| async {
        (StatusCode::NOT_FOUND, Json(json!({}))).into_response()
    }))
    .await;
    let spotify = spawn_spotify_pause_device_not_found().await;
    let dir = tempfile::TempDir::new().unwrap();
    let reclaim_sentinel = dir.path().join("reclaim").join("reclaim.request");
    let forcestop_sentinel = dir.path().join("forcestop").join("forcestop.request");

    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.subsystems.spotify_accounts_base = spotify.uri();
    cfg.subsystems.spotify_api_base = spotify.uri();
    cfg.spotify_token_path = write_dummy_token(&dir);
    cfg.reclaim_enabled = true;
    cfg.reclaim_sentinel_path = reclaim_sentinel.clone();
    cfg.forcestop_enabled = true;
    cfg.forcestop_sentinel_path = forcestop_sentinel.clone();
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    state.playback.switch_provider(Provider::Spotify).await;
    state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("listening/start");

    // Continues: the duck failure does not fail /listening/start and the
    // listen window is open for capture.
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let body: Value = serde_json::from_slice(&bytes).expect("parse json");
    assert_eq!(body["result"]["paused"], json!(false), "{body}");
    assert_eq!(body["result"]["source"], json!("spotify"), "{body}");
    assert!(body["result"]["listen_token"].as_u64().is_some(), "{body}");
    assert!(
        state.conversation.current().await.is_some(),
        "listen window armed"
    );

    // Logs the failure.
    let text = logs.text();
    let warns: Vec<&str> = text
        .lines()
        .filter(|l| {
            l.contains(" WARN ")
                && l.contains("listening_start: spotify pause failed")
                && l.contains("DeviceNotFound")
        })
        .collect();
    assert_eq!(warns.len(), 1, "one WARN naming DeviceNotFound:\n{text}");

    // No reclaim and no librespot restart.
    assert!(
        !reclaim_sentinel.exists(),
        "no reclaim sentinel written for a duck failure"
    );
    assert!(
        !forcestop_sentinel.exists(),
        "no librespot force-stop/restart sentinel written"
    );
    spotify.verify().await;
}
