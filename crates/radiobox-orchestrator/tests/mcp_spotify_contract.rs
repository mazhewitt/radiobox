//! HTTP contract checks for the `play_spotify` MCP endpoint, and for
//! `now_playing` choosing its source by `current_provider`.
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
use wiremock::matchers::{body_json, method, path, query_param};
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
    spawn_router_with_state(cfg).await.0
}

/// A router on `cfg`, with the `ServerState` handed back so a test can set
/// `current_provider` or seed now-playing.
async fn spawn_router_with_state(cfg: Config) -> (String, std::sync::Arc<ServerState>) {
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{}", addr), state)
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

/// Config with a valid (non-degraded) token file plus a mocked accounts
/// service, so the client can mint an access token and reach the API base.
async fn spotify_config(dir: &TempDir, accounts: &MockServer, api_base: String) -> Config {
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
    let mut cfg = test_config();
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api_base;
    cfg
}

/// A router on that config.
async fn spawn_with_spotify(dir: &TempDir, accounts: &MockServer, api_base: String) -> String {
    spawn_router(spotify_config(dir, accounts, api_base).await).await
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

// spec: spotify-playback/a-refused-play-that-never-starts-is-a-failure
// spec: spotify-playback/a-refused-track-play-whose-retry-is-also-refused-is-a-failure
#[tokio::test]
async fn play_spotify_play_403_with_no_playback_returns_502_spotify_play_failed() {
    // Pi, 2026-11-23: the play call answered 403 "Restriction violated",
    // librespot never reported `playing`, and the turn claimed success.
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:GAM", "name": "Generals And Majors",
                 "album": {"uri": "spotify:album:BLACKSEA", "name": "Black Sea"}}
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
        .respond_with(ResponseTemplate::new(403).set_body_string(
            r#"{"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#,
        ))
        // The `uris` play and its album retry are both refused.
        .expect(2)
        .mount(&api)
        .await;
    let base = spawn_with_spotify(&dir, &accounts, api.uri()).await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "track": "generals and majors", "artist": "xtc", "heard_text": "play generals and majors by xtc on spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "body: {body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "play_spotify");
    assert_eq!(body["error"]["kind"], "spotify_play_failed");
}

// spec: spotify-playback/a-refused-track-play-is-retried-as-its-album-and-plays
#[tokio::test]
async fn play_spotify_refused_track_play_retried_as_album_plays_and_names_the_track() {
    // Pi, 2026-11-23..26: `uris: [track]` is refused every time; the same
    // album as a context starts. The retry starts the album at the track,
    // and the answer still describes the track the user asked for.
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:GAM", "name": "Generals And Majors",
                 "album": {"uri": "spotify:album:BLACKSEA", "name": "Black Sea"}}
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
        .and(body_json(json!({ "uris": ["spotify:track:GAM"] })))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            r#"{"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#,
        ))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .and(body_json(json!({
            "context_uri": "spotify:album:BLACKSEA",
            "offset": { "uri": "spotify:track:GAM" },
        })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    let base = spawn_with_spotify(&dir, &accounts, api.uri()).await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "track": "generals and majors", "artist": "xtc", "heard_text": "play generals and majors by xtc on spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let result = &body["result"];
    assert_eq!(result["state"], "playing", "body: {body}");
    assert_eq!(result["context_type"], "track", "body: {body}");
    assert_eq!(result["context_uri"], "spotify:track:GAM", "body: {body}");
    assert_eq!(
        result["context_name"], "Generals And Majors",
        "body: {body}"
    );
}

/// Like `spawn_with_spotify` but with a resolver URL and the `ServerState`
/// handed back, so a test can set `current_provider` and seed now-playing.
async fn spawn_with_spotify_and_state(
    dir: &TempDir,
    accounts: &MockServer,
    api_base: String,
    resolver_url: String,
) -> (String, std::sync::Arc<ServerState>) {
    let mut cfg = spotify_config(dir, accounts, api_base).await;
    cfg.resolver_url = resolver_url;
    spawn_router_with_state(cfg).await
}

// spec: mcp-tool-surface/now-playing-reports-spotify-source-when-provider-is-spotify
#[tokio::test]
async fn now_playing_reports_spotify_source_when_provider_is_spotify() {
    use radiobox_orchestrator::resolve::contracts::contract;
    use radiobox_orchestrator::spotify::Provider;
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "is_playing": true,
            "progress_ms": 61000,
            "item": {
                "name": "Come Together",
                "duration_ms": 259000,
                "artists": [{"name": "The Beatles"}],
                "album": {"name": "Abbey Road"}
            }
        })))
        .mount(&api)
        .await;
    // The resolver is playing something else: a provider-blind handler
    // would report Radio 4 / tier2.
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    let (base, state) =
        spawn_with_spotify_and_state(&dir, &accounts, api.uri(), resolver.uri()).await;
    state.playback.switch_provider(Provider::Spotify).await;

    let r = reqwest::get(format!("{base}/mcp/tools/now_playing"))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.json::<Value>().await.unwrap();
    assert_eq!(body["ok"], true, "body: {body}");
    assert_eq!(body["result"]["state"], "playing", "body: {body}");
    assert_eq!(body["result"]["source"], "spotify", "body: {body}");
    assert_eq!(body["result"]["title"], "Come Together", "body: {body}");
    assert!(body["result"].get("stream_url").is_none(), "body: {body}");
    assert!(
        resolver.received_requests().await.unwrap().is_empty(),
        "resolver must not be asked when Spotify is current"
    );
}

// spec: mcp-tool-surface/now-playing-reflects-an-idle-resolver-when-provider-is-bbc
#[tokio::test]
async fn now_playing_reflects_an_idle_resolver_when_provider_is_bbc() {
    use radiobox_orchestrator::resolve::contracts::contract;
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    let (base, state) = spawn_with_spotify_and_state(
        &dir,
        &accounts,
        "http://127.0.0.1:9".to_string(),
        resolver.uri(),
    )
    .await;
    // A stale remembered play from earlier in the session.
    state
        .playback
        .update_now_playing(|np| {
            np.state = "playing".to_string();
            np.title = Some("More or Less".to_string());
            np.source = Some("tier1".to_string());
        })
        .await;

    let r = reqwest::get(format!("{base}/mcp/tools/now_playing"))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.json::<Value>().await.unwrap();
    assert_eq!(body["result"]["state"], "idle", "body: {body}");
    assert_eq!(body["result"]["title"], Value::Null, "body: {body}");
    assert_eq!(body["result"]["source"], Value::Null, "body: {body}");
    assert!(body["result"].get("stream_url").is_none(), "body: {body}");
}

/// GET `/mcp/tools/now_playing` with Spotify current against `api_base`;
/// the resolver is unreachable, so a provider-blind handler fails differently.
async fn spotify_now_playing_against(api_base: String) -> (StatusCode, Value) {
    use radiobox_orchestrator::spotify::Provider;
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let (base, state) =
        spawn_with_spotify_and_state(&dir, &accounts, api_base, "http://127.0.0.1:9".into()).await;
    state.playback.switch_provider(Provider::Spotify).await;
    let r = reqwest::get(format!("{base}/mcp/tools/now_playing"))
        .await
        .unwrap();
    (r.status(), r.json::<Value>().await.unwrap())
}

#[tokio::test]
async fn now_playing_spotify_degraded_returns_503_spotify_unauthorised() {
    // test_config's token file does not exist → the client is degraded.
    use radiobox_orchestrator::spotify::Provider;
    let (base, state) = spawn_router_with_state(test_config()).await;
    state.playback.switch_provider(Provider::Spotify).await;
    let r = reqwest::get(format!("{base}/mcp/tools/now_playing"))
        .await
        .unwrap();
    let status = r.status();
    let body = r.json::<Value>().await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "now_playing");
    assert_eq!(body["result"], Value::Null);
    assert_eq!(body["error"]["kind"], "spotify_unauthorised");
}

#[tokio::test]
async fn now_playing_spotify_api_5xx_returns_503_spotify_unreachable() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .mount(&api)
        .await;
    let (status, body) = spotify_now_playing_against(api.uri()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "now_playing");
    assert_eq!(body["result"], Value::Null);
    assert_eq!(body["error"]["kind"], "spotify_unreachable");
}

#[tokio::test]
async fn now_playing_spotify_api_4xx_returns_502_spotify_play_failed() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(403).set_body_string("Insufficient client scope"))
        .mount(&api)
        .await;
    let (status, body) = spotify_now_playing_against(api.uri()).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "body: {body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "now_playing");
    assert_eq!(body["result"], Value::Null);
    assert_eq!(body["error"]["kind"], "spotify_play_failed");
}

#[tokio::test]
async fn now_playing_spotify_204_is_idle_not_an_error() {
    // Nothing playing on Spotify is a real answer, not a failure.
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    let (status, body) = spotify_now_playing_against(api.uri()).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["result"]["state"], "idle");
    assert_eq!(body["result"]["source"], "spotify");
}
