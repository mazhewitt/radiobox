//! mcp-tool-surface: `search_spotify`, the search-only replay tool
//! (`.scratch/search-improvements/19-log-the-spotify-shortlist.md`, unit 2).
//! It runs the same search rungs as `play_spotify` and returns every rung's
//! shortlist, and never touches the player, the device or the provider state.
//!
//! The Spotify accounts service and Web API are wiremocks. The player routes
//! are mounted (so a stray call would succeed, not 404 unnoticed) and every
//! API request is read back.

use axum::http::StatusCode;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn_router(cfg: Config) -> (String, std::sync::Arc<ServerState>) {
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{}", addr), state)
}

fn base_config() -> Config {
    Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        ..Config::test_default()
    }
}

async fn spotify_config(dir: &TempDir, accounts: &MockServer, api: &MockServer) -> Config {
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
    let mut cfg = base_config();
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();
    cfg
}

async fn mount_search_and_player(api: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:WETDREAM", "name": "Wet Dream",
                 "artists": [{"name": "Wet Leg"}], "popularity": 70},
                {"uri": "spotify:track:COVER", "name": "Wet Dream",
                 "artists": [{"name": "Cover Band"}], "popularity": 10}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:WETLEG", "name": "Wet Leg",
                 "artists": [{"name": "Wet Leg"}], "popularity": 60}
            ]},
            "artists": {"items": [
                {"uri": "spotify:artist:WETLEG", "name": "Wet Leg", "popularity": 75}
            ]}
        })))
        .mount(api)
        .await;
    // Any player route answers success, so a call would not fail loudly.
    Mock::given(path_regex("^/v1/me/player.*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": "radiobox-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}
        ]})))
        .mount(api)
        .await;
}

// Proves openspec/changes/search-spotify-tool scenario "search_spotify returns
// the shortlist without touching the player"; tag + `spec_trace.py apply` on archive.
#[tokio::test]
async fn search_spotify_returns_every_rungs_shortlist_and_never_touches_the_player() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_search_and_player(&api).await;
    let (base, state) = spawn_router(spotify_config(&dir, &accounts, &api).await).await;

    // Advertised on the MCP surface.
    let served: Vec<Value> = reqwest::get(format!("{base}/mcp/tools"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        served
            .iter()
            .any(|t| t["function"]["name"] == "search_spotify"),
        "search_spotify is listed by GET /mcp/tools"
    );

    let provider_before = state.playback.current_provider().await;
    let r = reqwest::Client::new()
        .post(format!("{base}/mcp/tools/search_spotify"))
        .json(&json!({
            "track": "wet dream",
            "artist": "wet leg",
            "heard_text": "play wet dream by wet leg"
        }))
        .send()
        .await
        .unwrap();
    let status = r.status();
    let envelope = r.json::<Value>().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{envelope}");
    assert_eq!(envelope["ok"], json!(true));
    assert_eq!(envelope["tool"], json!("search_spotify"));
    assert_eq!(envelope["error"], Value::Null);

    // Both rungs: the structured field query and its free-text rendering,
    // even though the structured rung found something.
    let rungs = envelope["result"]["rungs"].as_array().expect("rungs array");
    let names: Vec<&str> = rungs.iter().map(|r| r["rung"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["structured", "freetext"], "{envelope}");
    assert_ne!(rungs[0]["q"], rungs[1]["q"]);

    // Every candidate of every kind, with artists and popularity, in kind order.
    let shortlist = rungs[0]["shortlist"].as_array().expect("shortlist array");
    let kinds: Vec<&str> = shortlist
        .iter()
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        vec!["track", "track", "album", "artist"],
        "{envelope}"
    );
    assert_eq!(shortlist[1]["artists"], json!(["Cover Band"]));
    assert_eq!(shortlist[2]["artists"], json!(["Wet Leg"]));
    assert_eq!(shortlist[3]["popularity"], json!(75));
    // `picked` marks the candidate play_spotify would have played.
    let picked: Vec<&Value> = shortlist
        .iter()
        .filter(|c| c["picked"] == json!(true))
        .collect();
    assert_eq!(picked.len(), 1, "{envelope}");
    assert_eq!(picked[0]["uri"], json!("spotify:track:WETDREAM"));

    // Nothing but searches reached the Web API.
    let requests = api.received_requests().await.unwrap_or_default();
    assert!(
        !requests
            .iter()
            .any(|r| r.url.path().starts_with("/v1/me/player")),
        "no /v1/me/player/* call: {:?}",
        requests
            .iter()
            .map(|r| r.url.path().to_string())
            .collect::<Vec<_>>()
    );
    assert!(requests.iter().all(|r| r.method.as_str() == "GET"));
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.url.path() == "/v1/search")
            .count(),
        2
    );
    assert_eq!(state.playback.current_provider().await, provider_before);
}

// Proves openspec/changes/search-spotify-tool scenario "search_spotify returns
// the shortlist without touching the player"; tag + `spec_trace.py apply` on archive.
#[tokio::test]
async fn search_spotify_with_empty_query_is_a_validation_error_with_no_api_call() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_search_and_player(&api).await;
    let (base, _state) = spawn_router(spotify_config(&dir, &accounts, &api).await).await;

    let r = reqwest::Client::new()
        .post(format!("{base}/mcp/tools/search_spotify"))
        .json(&json!({ "query": "   ", "heard_text": "..." }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let envelope = r.json::<Value>().await.unwrap();
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["tool"], json!("search_spotify"));
    assert_eq!(envelope["result"], Value::Null);
    assert_eq!(envelope["error"]["kind"], json!("validation"));
    assert!(api.received_requests().await.unwrap_or_default().is_empty());
}

// Proves openspec/changes/search-spotify-tool scenario "search_spotify returns
// the shortlist without touching the player"; tag + `spec_trace.py apply` on archive.
#[tokio::test]
async fn search_spotify_when_unauthorised_returns_a_typed_error() {
    let dir = TempDir::new().unwrap();
    let mut cfg = base_config();
    cfg.spotify_token_path = dir.path().join("missing-token.json");
    let (base, _state) = spawn_router(cfg).await;

    let r = reqwest::Client::new()
        .post(format!("{base}/mcp/tools/search_spotify"))
        .json(&json!({ "query": "wet leg", "heard_text": "play wet leg" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    let envelope = r.json::<Value>().await.unwrap();
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["tool"], json!("search_spotify"));
    assert_eq!(envelope["error"]["kind"], json!("spotify_unauthorised"));
}

#[tokio::test]
async fn search_spotify_is_not_shipped_to_the_voice_model() {
    // It must live in the shared module's MCP-only list (so a reverted tree
    // fails to compile or fails here) AND be absent from the voice union.
    let mcp_only = radiobox_common::skill_prompts::mcp_only_tools();
    assert!(
        mcp_only
            .iter()
            .any(|t| t["function"]["name"] == "search_spotify"),
        "search_spotify is defined in the shared module's MCP-only list"
    );
    let shared = radiobox_common::skill_prompts::default_intent_tools();
    assert!(
        !shared
            .iter()
            .any(|t| t["function"]["name"] == "search_spotify"),
        "search_spotify is a replay diagnostic; the voice model must never pick it"
    );
}
