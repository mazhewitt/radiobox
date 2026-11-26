//! audio-duck-on-wake: the wake pause and the end-of-listen resume cover BBC
//! and Spotify together (`.scratch/superseded-turn-resumes-under-newer-turn/02`,
//! unit 2).
//!
//! The two-source state: Spotify plays on the Radiobox (a `play_spotify`
//! through this orchestrator, so the device id is remembered, and librespot
//! reports `playing`), then a BBC stream is started and becomes the provider
//! while Spotify carries on. A wake pauses both and the window's end resumes
//! exactly what it paused.

mod http_common;

use axum::http::StatusCode;
use http_common::{env_guard, test_config};
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::spotify::Provider;
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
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

/// An orchestrator whose Spotify Web API and resolver are wiremocks; the
/// resolver answers `/pause` and `/unpause` from the generated contracts.
async fn rig() -> Rig {
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer",
        })))
        .mount(&accounts)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [{"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}]}
        })))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": RADIOBOX_DEVICE_ID, "name": "Radiobox", "is_active": true, "type": "Speaker"}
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
    Mock::given(method("POST"))
        .and(path("/pause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .mount(&resolver)
        .await;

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
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.listen_watchdog_ms = 60_000;
    cfg.spotify_token_path = token_path;
    cfg.resolver_url = resolver.uri();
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
    (status, r.json::<Value>().await.unwrap_or(Value::Null))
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

/// Every Spotify Web API request other than the token refresh.
async fn spotify_player_requests(rig: &Rig) -> usize {
    rig.api
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path().starts_with("/v1/me/player"))
        .count()
}

/// Poll `cond` against a bounded deadline.
async fn eventually<F, Fut>(what: &str, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        if cond().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for: {what}");
}

/// Spotify played on the Radiobox through this orchestrator (device id
/// remembered) and librespot reported `playing`.
async fn spotify_plays_on_the_radiobox(rig: &Rig) {
    let (status, body) = post(
        &rig.base,
        "/mcp/tools/play_spotify",
        json!({ "track": "running up that hill", "heard_text": "play running up that hill on spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "play_spotify: {body}");
    let (status, _) = post(&rig.base, "/spotify/event", json!({ "event": "playing" })).await;
    assert_eq!(status, StatusCode::OK);
}

/// A BBC stream is started and becomes the provider, as a successful BBC
/// play records it.
async fn bbc_becomes_the_provider(rig: &Rig) {
    rig.state.playback.switch_provider(Provider::Bbc).await;
    rig.state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
}

async fn wake(rig: &Rig) -> Value {
    let (status, body) = post(&rig.base, "/listening/start", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["result"].clone()
}

async fn cancel(rig: &Rig, token: u64) {
    let (status, _) = post(&rig.base, "/listening/cancel", json!({ "token": token })).await;
    assert_eq!(status, StatusCode::OK);
}

fn token_of(result: &Value) -> u64 {
    result["listen_token"].as_u64().expect("listen_token")
}

async fn intent_returns_to_playing(state: &Arc<ServerState>) {
    eventually("intent back to Playing", || {
        let state = state.clone();
        async move { matches!(state.conversation.intent().await, PlaybackIntent::Playing) }
    })
    .await;
}

fn device_ids(req: &wiremock::Request) -> Vec<String> {
    req.url
        .query_pairs()
        .filter(|(k, _)| k == "device_id")
        .map(|(_, v)| v.into_owned())
        .collect()
}

// spec: audio-duck-on-wake/wake-while-bbc-and-spotify-both-play-pauses-and-resumes-both
#[tokio::test]
async fn wake_with_bbc_provider_and_spotify_playing_pauses_both_and_resumes_both() {
    let _guard = env_guard();
    let rig = rig().await;
    spotify_plays_on_the_radiobox(&rig).await;
    bbc_becomes_the_provider(&rig).await;
    let plays_before = requests_to(&rig.api, "PUT", "/v1/me/player/play")
        .await
        .len();

    let result = wake(&rig).await;

    assert_eq!(
        requests_to(&rig.resolver, "POST", "/pause").await.len(),
        1,
        "one resolver pause"
    );
    let pauses = requests_to(&rig.api, "PUT", "/v1/me/player/pause").await;
    assert_eq!(pauses.len(), 1, "one Spotify pause: {result}");
    assert_eq!(device_ids(&pauses[0]), vec![RADIOBOX_DEVICE_ID.to_string()]);
    assert_eq!(result["paused"], json!(true), "{result}");

    cancel(&rig, token_of(&result)).await;

    assert_eq!(
        requests_to(&rig.resolver, "POST", "/unpause").await.len(),
        1,
        "one resolver resume"
    );
    let plays = requests_to(&rig.api, "PUT", "/v1/me/player/play").await;
    assert_eq!(plays.len() - plays_before, 1, "one Spotify resume");
    assert!(
        plays.last().unwrap().body.is_empty(),
        "resume carries no body (existing context)"
    );
    intent_returns_to_playing(&rig.state).await;
}

// spec: audio-duck-on-wake/wake-while-only-bbc-plays-makes-no-spotify-request
#[tokio::test]
async fn wake_with_bbc_provider_and_spotify_idle_makes_no_spotify_request() {
    let _guard = env_guard();
    let rig = rig().await;
    spotify_plays_on_the_radiobox(&rig).await;
    // The phone paused Spotify; then BBC was started.
    let (status, _) = post(&rig.base, "/spotify/event", json!({ "event": "paused" })).await;
    assert_eq!(status, StatusCode::OK);
    bbc_becomes_the_provider(&rig).await;
    let spotify_before = spotify_player_requests(&rig).await;

    let result = wake(&rig).await;
    assert_eq!(result["paused"], json!(true), "{result}");
    assert!(result.get("source").is_none(), "{result}");
    assert_eq!(requests_to(&rig.resolver, "POST", "/pause").await.len(), 1);

    cancel(&rig, token_of(&result)).await;
    assert_eq!(
        requests_to(&rig.resolver, "POST", "/unpause").await.len(),
        1
    );
    intent_returns_to_playing(&rig.state).await;
    assert_eq!(
        spotify_player_requests(&rig).await,
        spotify_before,
        "zero Spotify requests"
    );
}

// spec: audio-duck-on-wake/wake-detection-while-spotify-is-playing-pauses-via-the-spotify-web-api
#[tokio::test]
async fn wake_with_spotify_provider_and_librespot_playing_pauses_and_resumes_spotify_only() {
    let _guard = env_guard();
    let rig = rig().await;
    spotify_plays_on_the_radiobox(&rig).await;
    assert_eq!(
        rig.state.playback.current_provider().await,
        Provider::Spotify
    );
    let plays_before = requests_to(&rig.api, "PUT", "/v1/me/player/play")
        .await
        .len();

    let result = wake(&rig).await;
    assert_eq!(result["paused"], json!(true), "{result}");
    assert_eq!(result["source"], json!("spotify"), "{result}");
    assert_eq!(
        requests_to(&rig.api, "PUT", "/v1/me/player/pause")
            .await
            .len(),
        1
    );
    assert!(
        requests_to(&rig.resolver, "POST", "/pause")
            .await
            .is_empty(),
        "no resolver pause"
    );

    cancel(&rig, token_of(&result)).await;
    let plays = requests_to(&rig.api, "PUT", "/v1/me/player/play").await;
    assert_eq!(plays.len() - plays_before, 1, "one Spotify resume");
    assert!(
        requests_to(&rig.resolver, "POST", "/unpause")
            .await
            .is_empty(),
        "no resolver resume"
    );
    intent_returns_to_playing(&rig.state).await;
}

// spec: audio-duck-on-wake/a-user-stop-during-a-two-source-window-resumes-neither
#[tokio::test]
async fn stop_everything_during_a_two_source_window_resumes_neither() {
    let _guard = env_guard();
    let rig = rig().await;
    spotify_plays_on_the_radiobox(&rig).await;
    bbc_becomes_the_provider(&rig).await;
    let plays_before = requests_to(&rig.api, "PUT", "/v1/me/player/play")
        .await
        .len();

    let result = wake(&rig).await;
    assert_eq!(requests_to(&rig.resolver, "POST", "/pause").await.len(), 1);
    assert_eq!(
        requests_to(&rig.api, "PUT", "/v1/me/player/pause")
            .await
            .len(),
        1
    );

    // The user says "stop everything" in the window.
    let (status, body) = post(&rig.base, "/say", json!({ "text": "stop everything" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        rig.state.conversation.intent().await,
        PlaybackIntent::UserStopped
    );
    cancel(&rig, token_of(&result)).await;
    assert_eq!(
        rig.state.conversation.current().await,
        None,
        "the window ended"
    );

    assert!(
        requests_to(&rig.resolver, "POST", "/unpause")
            .await
            .is_empty(),
        "no resolver resume"
    );
    assert_eq!(
        requests_to(&rig.api, "PUT", "/v1/me/player/play")
            .await
            .len(),
        plays_before,
        "no Spotify resume"
    );
    assert_eq!(
        rig.state.conversation.intent().await,
        PlaybackIntent::UserStopped
    );
}
