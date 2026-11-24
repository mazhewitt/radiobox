//! `now_playing` while Spotify is the current provider, end to end: the MCP
//! `GET /mcp/tools/now_playing` envelope, and the voice path (`/say "what's
//! playing"`) deciding whether to speak. Spotify's Web API and Piper are
//! stubbed; the resolver is unreachable, so a provider-blind handler fails.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const UNREACHABLE: &str = "http://127.0.0.1:9";

/// A non-degraded Spotify client: a token file plus a mocked accounts service.
async fn with_spotify(mut cfg: Config, dir: &TempDir, accounts: &MockServer, api: &MockServer) -> Config {
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state user-read-currently-playing",
        })
        .to_string(),
    )
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expires_in": 3600,
            "token_type": "Bearer",
        })))
        .mount(accounts)
        .await;
    cfg.dry_run = false;
    cfg.resolver_url = UNREACHABLE.to_string();
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();
    cfg
}

async fn mount_currently_playing(api: &MockServer, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(response)
        .mount(api)
        .await;
}

fn playing_track() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "is_playing": true,
        "progress_ms": 61000,
        "item": {
            "name": "Come Together",
            "duration_ms": 259000,
            "artists": [{"name": "The Beatles"}],
            "album": {"name": "Abbey Road"}
        }
    }))
}

async fn currently_playing_calls(api: &MockServer) -> usize {
    api.received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "GET" && r.url.path() == "/v1/me/player/currently-playing")
        .count()
}

/// GET `/mcp/tools/now_playing` on a served router with Spotify current.
async fn mcp_now_playing(cfg: Config) -> (StatusCode, Value) {
    let state = ServerState::new(cfg).expect("server state");
    state.playback.switch_provider(Provider::Spotify).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let r = reqwest::get(format!("http://{addr}/mcp/tools/now_playing"))
        .await
        .unwrap();
    (r.status(), r.json::<Value>().await.unwrap())
}

/// `/say "what's playing"` with Spotify current, TTS enabled against a
/// counting Piper stub; returns the envelope and the texts Piper was sent.
async fn voice_now_playing(api: &MockServer) -> (StatusCode, Value, Arc<Mutex<Vec<String>>>) {
    let (piper, spoken) = spawn_piper_capturing_text().await;
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let cfg = with_spotify(
        config_with_tts_satellite(&piper.base_url, UNREACHABLE),
        &dir,
        &accounts,
        api,
    )
    .await;
    let state = ServerState::new(cfg).expect("server state");
    state.playback.switch_provider(Provider::Spotify).await;
    let (status, body) = post_say_text(router(state), "what's playing").await;
    (status, body, spoken)
}

// spec: playback/now-playing-while-current-provider-is-spotify-hits-spotify-web-api
#[tokio::test]
async fn mcp_now_playing_with_spotify_provider_maps_currently_playing() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_currently_playing(&api, playing_track()).await;
    let cfg = with_spotify(test_config(), &dir, &accounts, &api).await;

    let (status, body) = mcp_now_playing(cfg).await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(currently_playing_calls(&api).await, 1);
    assert_eq!(body["ok"], true, "body: {body}");
    let result = &body["result"];
    assert_eq!(result["state"], "playing", "body: {body}");
    assert_eq!(result["title"], "Come Together", "body: {body}");
    assert_eq!(result["position_s"], 61.0, "body: {body}");
    assert_eq!(result["duration_s"], 259.0, "body: {body}");
    assert_eq!(result["source"], "spotify", "body: {body}");
    assert!(result.get("stream_url").is_none(), "body: {body}");
    assert!(body.get("stream_url").is_none(), "body: {body}");
}

// spec: playback/now-playing-reports-idle-when-spotify-is-the-provider-but-nothing-is-playing
#[tokio::test]
async fn mcp_now_playing_with_spotify_provider_and_204_reports_idle() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_currently_playing(&api, ResponseTemplate::new(204)).await;
    let cfg = with_spotify(test_config(), &dir, &accounts, &api).await;

    let (status, body) = mcp_now_playing(cfg).await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(currently_playing_calls(&api).await, 1);
    let result = &body["result"];
    assert_eq!(result["state"], "idle", "body: {body}");
    assert!(
        result.get("title").map_or(true, Value::is_null),
        "title must be null: {body}"
    );
    assert_eq!(result["source"], "spotify", "body: {body}");
}

// spec: playback/now-playing-suppresses-tts-when-spotify-is-actively-playing
#[tokio::test]
async fn voice_now_playing_while_spotify_plays_speaks_nothing() {
    let _guard = env_guard();
    let api = MockServer::start().await;
    mount_currently_playing(&api, playing_track()).await;

    let (status, body, spoken) = voice_now_playing(&api).await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], "now_playing", "body: {body}");
    assert_eq!(currently_playing_calls(&api).await, 1);
    let result = &body["result"];
    assert_eq!(result["state"], "playing", "body: {body}");
    assert_eq!(result["title"], "Come Together", "body: {body}");
    assert_eq!(result["source"], "spotify", "body: {body}");
    assert!(result.get("tts").is_none(), "no tts diagnostic: {body}");
    assert!(
        spoken.lock().unwrap().is_empty(),
        "no Piper request while Spotify plays: {:?}",
        spoken.lock().unwrap()
    );
}

async fn assert_voice_idle_speaks_nothing_is_playing(response: ResponseTemplate) {
    let api = MockServer::start().await;
    mount_currently_playing(&api, response).await;

    let (status, body, spoken) = voice_now_playing(&api).await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], "now_playing", "body: {body}");
    let result = &body["result"];
    assert_eq!(result["state"], "idle", "body: {body}");
    assert_eq!(result["source"], "spotify", "body: {body}");
    assert!(result.get("tts").is_some(), "tts diagnostic populated: {body}");
    assert_eq!(
        *spoken.lock().unwrap(),
        vec!["Nothing is playing.".to_string()],
        "idle Spotify speaks the spec'd text"
    );
}

// spec: playback/now-playing-still-speaks-when-spotify-is-idle
#[tokio::test]
async fn voice_now_playing_with_spotify_204_speaks_nothing_is_playing() {
    let _guard = env_guard();
    assert_voice_idle_speaks_nothing_is_playing(ResponseTemplate::new(204)).await;
}

// spec: playback/now-playing-still-speaks-when-spotify-is-idle
#[tokio::test]
async fn voice_now_playing_with_spotify_itemless_200_speaks_nothing_is_playing() {
    let _guard = env_guard();
    assert_voice_idle_speaks_nothing_is_playing(
        ResponseTemplate::new(200)
            .set_body_json(serde_json::json!({"is_playing": false, "item": null})),
    )
    .await;
}
