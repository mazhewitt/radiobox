//! audio-duck-on-wake: the wake-word pause for Spotify is aimed at the
//! Radiobox Connect device, not at whichever device is active on the account.
//!
//! A bare `PUT /v1/me/player/pause` pauses the account's active device. If
//! the session was moved to a phone after a voice-started play, a wake in the
//! kitchen would pause the phone. The orchestrator remembers the device id
//! the last successful `play_spotify` started playback on and sends it with
//! the wake pause (`.scratch/spec-trace-followups/28-…`, Maz 2026-11-23:
//! option 2). With no remembered id (Spotify started from the app, or the
//! orchestrator restarted) the pause stays bare: librespot reported itself
//! playing, so the Radiobox is the active device.

use axum::http::StatusCode;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::spotify::Provider;
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};
use std::sync::Arc;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const RADIOBOX_DEVICE_ID: &str = "kitchen-id";

struct Rig {
    base: String,
    state: Arc<ServerState>,
    api: MockServer,
    resolver: MockServer,
    _accounts: MockServer,
    _token_dir: TempDir,
}

/// An orchestrator whose Spotify Web API and resolver are wiremocks. The
/// account has two devices: a phone that is the ACTIVE one, and the Radiobox.
async fn rig() -> Rig {
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = MockServer::start().await;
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
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}
            ]}
        })))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": "phone-id", "name": "Someone's phone", "is_active": true, "type": "Smartphone"},
            {"id": RADIOBOX_DEVICE_ID, "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})))
        .mount(&api)
        .await;
    for p in ["/v1/me/player", "/v1/me/player/play", "/v1/me/player/pause"] {
        Mock::given(method("PUT"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(204))
            .mount(&api)
            .await;
    }

    let token_dir = TempDir::new().unwrap();
    let token_path = token_dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state user-read-playback-state",
        })
        .to_string(),
    )
    .unwrap();
    let mut cfg = Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        spotify_token_path: token_path,
        resolver_url: resolver.uri(),
        ..Config::test_default()
    };
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();

    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    Rig {
        base: format!("http://{addr}"),
        state,
        api,
        resolver,
        _accounts: accounts,
        _token_dir: token_dir,
    }
}

async fn post(base: &str, route: &str, body: Value) -> (StatusCode, Value) {
    let r = reqwest::Client::new()
        .post(format!("{base}{route}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = r.status();
    (status, r.json::<Value>().await.unwrap())
}

async fn requests_to(server: &MockServer, method_name: &str, p: &str) -> Vec<wiremock::Request> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.method.as_str() == method_name && r.url.path() == p)
        .collect()
}

// spec: audio-duck-on-wake/wake-detection-while-spotify-is-playing-pauses-via-the-spotify-web-api
#[tokio::test]
async fn wake_after_play_spotify_pauses_the_radiobox_device_not_the_active_one() {
    let rig = rig().await;

    // GIVEN a successful play_spotify set current_provider to Spotify.
    let (status, body) = post(
        &rig.base,
        "/mcp/tools/play_spotify",
        json!({ "track": "running up that hill", "heard_text": "play running up that hill on spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "play_spotify: {body}");
    assert_eq!(rig.state.playback.current_provider().await, Provider::Spotify);
    let resolver_pauses_before = requests_to(&rig.resolver, "POST", "/pause").await.len();

    // WHEN the satellite POSTs /listening/start on a wake.
    let (status, body) = post(&rig.base, "/listening/start", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // THEN one Web API pause, aimed at the Radiobox device by id.
    let pauses = requests_to(&rig.api, "PUT", "/v1/me/player/pause").await;
    assert_eq!(pauses.len(), 1, "exactly one Web API pause");
    let device_ids: Vec<String> = pauses[0]
        .url
        .query_pairs()
        .filter(|(k, _)| k == "device_id")
        .map(|(_, v)| v.into_owned())
        .collect();
    assert_eq!(
        device_ids,
        vec![RADIOBOX_DEVICE_ID.to_string()],
        "the pause must name the Radiobox device, not fall to the account's active device (the phone): {}",
        pauses[0].url
    );
    // AND the resolver's /pause is not called.
    assert_eq!(
        requests_to(&rig.resolver, "POST", "/pause").await.len(),
        resolver_pauses_before,
        "no resolver /pause on the Spotify branch"
    );
    // AND the satellite is told {paused: true, source: "spotify"}.
    assert_eq!(body["result"]["paused"], json!(true), "{body}");
    assert_eq!(body["result"]["source"], json!("spotify"), "{body}");
}

#[tokio::test]
async fn wake_with_no_remembered_device_sends_the_bare_pause() {
    let rig = rig().await;

    // GIVEN Spotify owns playback without a play_spotify through this
    // orchestrator (started from the app: librespot's `playing` event).
    rig.state.playback.switch_provider(Provider::Spotify).await;

    let (status, body) = post(&rig.base, "/listening/start", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let pauses = requests_to(&rig.api, "PUT", "/v1/me/player/pause").await;
    assert_eq!(pauses.len(), 1, "exactly one Web API pause");
    assert_eq!(
        pauses[0].url.query(),
        None,
        "no device id is known, so the pause is the bare one"
    );
    assert!(
        requests_to(&rig.api, "GET", "/v1/me/player/devices").await.is_empty(),
        "the wake path must not add a device lookup round trip"
    );
    assert_eq!(body["result"]["paused"], json!(true), "{body}");
}
