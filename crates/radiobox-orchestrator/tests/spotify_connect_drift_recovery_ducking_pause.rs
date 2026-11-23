//! `spotify-connect-drift-recovery`: a listening-start audio duck (the Spotify
//! `pause` call) that fails with a 5xx is logged and the turn continues; it
//! never signals a librespot restart trigger (reclaim or force-stop).
//!
//! Drives the real `POST /listening/start` handler with Spotify owning
//! playback, a wiremock Spotify whose pause answers 500, and real reclaim /
//! force-stop clients over temp sentinel paths.
//!
//! This file holds ONE test on purpose: it installs a process-global tracing
//! subscriber to capture the warn line, which must not race other tests.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::{Provider, SpotifyClient};
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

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

fn config(dir: &TempDir) -> Config {
    Config {
        dry_run: false,
        // Nothing listens here: the zone read fails fast and falls back to
        // the kitchen (pause) behaviour.
        resolver_url: "http://127.0.0.1:9".to_string(),
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        spotify_token_path: dir.path().join("spotify-token-unused.json"),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        shelly_credentials: None,
        reclaim_enabled: true,
        reclaim_sentinel_path: dir.path().join("reclaim/reclaim.request"),
        reclaim_timeout_ms: 1_500,
        reclaim_poll_interval_ms: 20,
        reclaim_cooldown_ms: 50,
        forcestop_enabled: true,
        forcestop_sentinel_path: dir.path().join("reclaim/forcestop.request"),
        forcestop_cooldown_ms: 50,
        ..Config::test_default()
    }
}

// spec: spotify-connect-drift-recovery/ducking-calls-do-not-trigger-drift-recovery
#[tokio::test]
async fn listening_start_spotify_pause_5xx_logs_and_continues_without_restart_trigger() {
    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("the only subscriber in this binary");

    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expires_in": 3600,
            "token_type": "Bearer",
        })))
        .mount(&accounts)
        .await;
    // WHEN: the listening-start duck (`pause`) fails with a transfer error.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .expect(1)
        .mount(&api)
        .await;

    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        })
        .to_string(),
    )
    .unwrap();
    let spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );
    let base = ServerState::new(config(&dir)).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc refs"));
    inner.spotify_client = spotify_client;
    let state = Arc::new(inner);
    state.playback.switch_provider(Provider::Spotify).await;

    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("listening/start");

    // THEN: continues — the window opens (200 + listen token), unpaused.
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["result"]["source"], "spotify", "{body}");
    assert_eq!(body["result"]["paused"], false, "{body}");
    assert!(body["result"]["listen_token"].as_u64().is_some(), "{body}");

    // ... logs the failure ...
    let out = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        out.lines()
            .any(|l| l.contains("WARN") && l.contains("listening_start: spotify pause failed")),
        "no pause-failure warn line in: {out}"
    );

    // ... and signals no restart trigger.
    assert!(
        !dir.path().join("reclaim/forcestop.request").exists(),
        "a failing duck must not signal the force-stop trigger"
    );
    assert!(
        !dir.path().join("reclaim/reclaim.request").exists(),
        "a failing duck must not signal the reclaim trigger"
    );
    api.verify().await;
}
