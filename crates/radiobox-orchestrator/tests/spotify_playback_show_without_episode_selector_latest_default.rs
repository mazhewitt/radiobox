//! Spotify playback: a `play_spotify(show)` dispatch with no `episode`
//! selector keeps the latest-episode default, never reads
//! `currently-playing` and never fetches the dated episode page the
//! selector path parses.
//!
//! Drives `/say` end to end. The Ollama stub answers the scoped extraction
//! with `play_spotify(show = "Hard Fork")` and no `episode` field; the
//! Spotify Web API is a wiremock that serves the `type=show` search, the
//! `limit=1` episode page, the device list, the transfer and the play, and
//! records every request so the test can read the exact call chain.

mod http_common;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// Ollama stub that answers with `play_spotify(show = <show>)` and no
/// `episode` field.
async fn spawn_show_without_episode_ollama(show: &'static str) -> TestServer {
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(_body): Json<Value>| async move {
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "tool_calls": [{
                            "function": {
                                "name": "play_spotify",
                                "arguments": { "show": show }
                            }
                        }]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
    spawn_server(app).await
}

async fn mount_spotify_show_with_latest_episode(
    accounts: &MockServer,
    api: &MockServer,
    show: &str,
) {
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
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "show"))
        .and(query_param("q", show))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "shows": {"items": [
                {"uri": "spotify:show:TOPSHOW", "name": show},
                {"uri": "spotify:show:SECONDSHOW", "name": "Somebody Else"}
            ]}
        })))
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/TOPSHOW/episodes"))
        .and(query_param("limit", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [
                {"uri": "spotify:episode:NEWEST", "name": "Newest episode"}
            ]
        })))
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;
}

fn query_value(req: &Request, key: &str) -> Option<String> {
    req.url
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// Runs one `/say` turn whose scoped extraction yields
/// `play_spotify(show = <llm_show>)` and returns every Spotify Web API
/// request, in order.
async fn run_turn(utterance: &str, llm_show: &'static str) -> Vec<Request> {
    let _guard = env_guard();
    let resolver = MockServer::start().await;
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_spotify_show_with_latest_episode(&accounts, &api, llm_show).await;
    let ollama = spawn_show_without_episode_ollama(llm_show).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let token_path = tmp.path().join("spotify-token.json");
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
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.uri();
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();

    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);
    let (status, body) = post_say_text(app, utterance).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    api.received_requests().await.unwrap_or_default()
}

// spec: spotify-playback/no-episode-selector-keeps-the-latest-episode-default
#[tokio::test]
async fn show_without_episode_selector_plays_latest_without_currently_playing() {
    // WHEN play_spotify(show = "Hard Fork") is dispatched with no episode.
    let api_requests = run_turn("play the podcast Hard Fork", "Hard Fork").await;

    // THEN the latest episode (position 0 of a limit=1 page) is played.
    let episodes: Vec<&Request> = api_requests
        .iter()
        .filter(|r| r.url.path().starts_with("/v1/shows/"))
        .collect();
    assert_eq!(episodes.len(), 1, "expected exactly one episode-list fetch");
    assert_eq!(query_value(episodes[0], "limit").as_deref(), Some("1"));
    let play = api_requests
        .iter()
        .find(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player/play")
        .expect("no play request");
    let play_body: Value = serde_json::from_slice(&play.body).expect("play body is json");
    assert_eq!(play_body["uris"], json!(["spotify:episode:NEWEST"]), "body: {play_body}");

    // AND currently-playing is never read; and with only a one-item page
    // fetched there is no episode list whose dates could be parsed.
    assert!(
        !api_requests
            .iter()
            .any(|r| r.url.path().contains("currently-playing")),
        "currently-playing was read on the no-selector path"
    );
}
