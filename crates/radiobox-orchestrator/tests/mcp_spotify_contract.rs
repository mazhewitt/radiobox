//! HTTP contract checks for the `play_spotify` MCP endpoint.
//!
//! Only validation-and-discovery is exercised here — the success path
//! requires mocking accounts.spotify.com + api.spotify.com (the
//! SpotifyClient's wiremock-backed unit tests already cover the call
//! semantics), and the live E2E smoke is in group 11.

use axum::http::StatusCode;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn test_config() -> Config {
    Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/spotify-token-nonexistent-for-mcp-contract.json",
        ),
        ..Config::test_default()
    }
}

async fn spawn_orchestrator() -> String {
    spawn_router(test_config()).await
}

async fn spawn_router(cfg: Config) -> String {
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{}", addr)
}

async fn json_post(base: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let r = reqwest::Client::new()
        .post(format!("{base}{path}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = r.status();
    let body = r.json::<Value>().await.unwrap();
    (status, body)
}

#[tokio::test]
async fn mcp_tools_lists_play_spotify_schema() {
    let base = spawn_orchestrator().await;
    let r = reqwest::get(format!("{base}/mcp/tools")).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.json::<Value>().await.unwrap();
    let arr = body.as_array().expect("schema list");
    let names: Vec<&str> = arr
        .iter()
        .filter_map(|v| {
            v.get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
        })
        .collect();
    assert!(
        names.contains(&"play_spotify"),
        "play_spotify missing from /mcp/tools: {names:?}"
    );
}

#[tokio::test]
async fn play_spotify_empty_query_returns_400_validation() {
    let base = spawn_orchestrator().await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "", "heard_text": "hey jarvis play spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"]["kind"], "validation");
    assert_eq!(body["tool"], "play_spotify");
}

#[tokio::test]
async fn play_spotify_whitespace_query_returns_400_validation() {
    let base = spawn_orchestrator().await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "   ", "heard_text": "x" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["kind"], "validation");
}

#[tokio::test]
async fn play_spotify_missing_query_returns_400_validation() {
    let base = spawn_orchestrator().await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "heard_text": "x" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["kind"], "validation");
}

// spec: mcp-tool-surface/play-spotify-when-spotify-is-unauthorised-returns-a-typed-error
#[tokio::test]
async fn play_spotify_degraded_client_returns_503_spotify_unauthorised() {
    // Token file is non-existent → SpotifyClient is degraded → the voice
    // path speaks "not authorised"; the MCP envelope is a typed 503.
    let base = spawn_orchestrator().await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "Charli XCX", "heard_text": "play charli xcx on spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "play_spotify");
    assert_eq!(body["result"], Value::Null);
    assert_eq!(body["error"]["kind"], "spotify_unauthorised");
}

/// A valid (non-degraded) token file plus a mocked accounts service, so the
/// client can mint an access token and reach the API base under test.
async fn spawn_with_spotify(dir: &TempDir, accounts: &MockServer, api_base: String) -> String {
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
    let mut cfg = test_config();
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api_base;
    spawn_router(cfg).await
}

// spec: mcp-tool-surface/spotify-web-api-is-unreachable
#[tokio::test]
async fn play_spotify_api_unreachable_returns_503_spotify_unreachable() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    // Port 9 (discard) is refused on loopback — the API base is unreachable.
    let base = spawn_with_spotify(&dir, &accounts, "http://127.0.0.1:9".to_string()).await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "Charli XCX", "heard_text": "play charli xcx on spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "play_spotify");
    assert_eq!(body["result"], Value::Null);
    assert_eq!(body["error"]["kind"], "spotify_unreachable");
    // The orchestrator is still up and answering.
    let r = reqwest::get(format!("{base}/mcp/tools")).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

// spec: mcp-tool-surface/spotify-play-call-fails-with-a-non-401-5xx
#[tokio::test]
async fn play_spotify_play_call_5xx_returns_502_spotify_play_failed() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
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
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(502).set_body_string("Bad Gateway"))
        .mount(&api)
        .await;
    let base = spawn_with_spotify(&dir, &accounts, api.uri()).await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "track": "running up that hill", "heard_text": "play running up that hill on spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "body: {body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "play_spotify");
    assert_eq!(body["result"], Value::Null);
    assert_eq!(body["error"]["kind"], "spotify_play_failed");
}
