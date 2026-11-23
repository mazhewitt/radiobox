//! `play_spotify` with an empty or whitespace-only query is rejected with a
//! 400 validation envelope before any Spotify Web API call is issued.
//!
//! The Spotify client here is healthy (valid token file, mocked accounts
//! service), so a request that slipped past validation would reach the
//! mocked API base; the test counts the requests that arrive there.

use axum::http::StatusCode;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn healthy_spotify_router(dir: &TempDir, accounts: &MockServer, api: &MockServer) -> String {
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
    // Any API request at all answers 200 with an empty body; the test only
    // counts that it arrived.
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(api)
        .await;
    let mut cfg = Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        ..Config::test_default()
    };
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{}", addr)
}

// spec: mcp-tool-surface/play-spotify-with-empty-or-whitespace-only-query
#[tokio::test]
async fn play_spotify_empty_or_whitespace_query_is_400_validation_with_no_spotify_api_call() {
    for query in ["", "   ", "\t \n"] {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        let base = healthy_spotify_router(&dir, &accounts, &api).await;

        let r = reqwest::Client::new()
            .post(format!("{base}/mcp/tools/play_spotify"))
            .json(&json!({ "query": query, "heard_text": "play spotify" }))
            .send()
            .await
            .unwrap();
        let status = r.status();
        let body = r.json::<Value>().await.unwrap();

        assert_eq!(status, StatusCode::BAD_REQUEST, "query {query:?}: {body}");
        assert_eq!(body["ok"], false, "query {query:?}: {body}");
        assert_eq!(body["tool"], "play_spotify", "query {query:?}: {body}");
        assert_eq!(body["result"], Value::Null, "query {query:?}: {body}");
        assert_eq!(body["error"]["kind"], "validation", "query {query:?}: {body}");
        let message = body["error"]["message"].as_str().unwrap_or("");
        assert!(!message.is_empty(), "query {query:?}: no error message: {body}");

        let api_requests = api.received_requests().await.unwrap();
        assert!(
            api_requests.is_empty(),
            "query {query:?}: Spotify Web API was called: {api_requests:?}"
        );
    }
}
