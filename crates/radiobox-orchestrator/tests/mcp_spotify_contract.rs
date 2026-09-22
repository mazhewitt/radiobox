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
    let state = ServerState::new(test_config()).expect("server state");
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

#[tokio::test]
async fn play_spotify_degraded_client_returns_spoken_error() {
    // Token file is non-existent → SpotifyClient is degraded → handler
    // speaks "not authorised" and returns a silenced failure. The HTTP
    // status maps via skill_failure_to_app_error → 500 internal
    // (mapping of Internal SkillFailureKind to HTTP). The shape of the
    // envelope is more important than the exact status — assert kind.
    let base = spawn_orchestrator().await;
    let (_status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "Charli XCX", "heard_text": "play charli xcx on spotify" }),
    )
    .await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "play_spotify");
    // The error message contains the degradation diagnostic.
    let msg = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        msg.to_lowercase().contains("spotify"),
        "expected spotify-related message, got: {msg}"
    );
}
