//! Spotify playback: a show name that BBC's tier1 catalog also carries
//! ("In Our Time", `b006qykl`) routes to Spotify when the utterance has
//! the `podcast` marker noun.
//!
//! Drives `/say` end to end. The resolver is a wiremock that knows In Our
//! Time (answers `/play` and `/resolve` for it) and records every request;
//! the Ollama stub records each chat request and answers the scoped
//! extraction with `play_spotify(show = "in our time")`; the Spotify Web
//! API is a wiremock that only serves a `type=show` search for
//! "in our time" and the Connect device transfer + play.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Ollama stub that records every `/api/chat` request body and answers
/// with `play_spotify(show = "in our time")`.
async fn spawn_recording_spotify_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_route = seen.clone();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen_route.clone();
                async move {
                    seen.lock().unwrap().push(body);
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "play_spotify",
                                    "arguments": { "show": "in our time" }
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(app).await, seen)
}

/// A resolver whose tier1 catalog carries In Our Time: it would happily
/// resolve and play `b006qykl` if asked.
async fn mount_resolver_knowing_in_our_time(resolver: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                contract("play/tier1")
                    .with_field("title", json!("In Our Time"))
                    .with_field("programme_id", json!("b006qykl")),
            ),
        )
        .mount(resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/resolve"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                contract("resolve-chosen/tier1")
                    .with_field("title", json!("In Our Time"))
                    .with_field("programme_id", json!("b006qykl")),
            ),
        )
        .mount(resolver)
        .await;
}

async fn mount_spotify_show_playback(accounts: &MockServer, api: &MockServer) {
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
        .and(query_param("q", "in our time"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "shows": {"items": [
                {"uri": "spotify:show:IN_OUR_TIME", "name": "In Our Time"}
            ]}
        })))
        .expect(1)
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
        .and(body_partial_json(json!({ "device_ids": ["kitchen-id"] })))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(api)
        .await;
}

fn tool_names(chat_body: &Value) -> Vec<String> {
    chat_body["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// spec: spotify-playback/show-name-overlapping-bbc-tier1-catalog-routes-spotify-when-marker-present
#[tokio::test]
async fn play_in_our_time_podcast_routes_to_spotify_show_not_bbc_resolver() {
    let _guard = env_guard();
    let resolver = MockServer::start().await;
    mount_resolver_knowing_in_our_time(&resolver).await;
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_spotify_show_playback(&accounts, &api).await;
    let (ollama, chats) = spawn_recording_spotify_ollama().await;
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
    let app = router(state.clone());

    // WHEN the user utters "play in our time podcast".
    let (status, body) = post_say_text(app, "play in our time podcast").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // THEN the orchestrator routes to play_spotify(show = "in our time"):
    // the Spotify skill's scoped extraction (tools = [play_spotify] only)
    // is the one LLM call made for the turn ...
    let chats = chats.lock().unwrap().clone();
    assert!(!chats.is_empty(), "no LLM extraction call was made");
    for chat in &chats {
        assert_eq!(tool_names(chat), vec!["play_spotify".to_string()], "chat: {chat}");
    }
    // ... and its show field drives a type=show search for "in our time"
    // (verified by the search mock's expect(1) on drop).

    // AND no resolver /play (kind audio), AND no BBC catalog lookup at all:
    // the resolver that owns the tier1 podcast catalog is never asked.
    let resolver_requests = resolver.received_requests().await.unwrap_or_default();
    assert!(
        resolver_requests.is_empty(),
        "resolver was consulted: {:?}",
        resolver_requests
            .iter()
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .collect::<Vec<_>>()
    );

    // AND playback proceeds via the Spotify Connect device.
    let api_requests = api.received_requests().await.unwrap_or_default();
    let played_on_device = api_requests.iter().any(|r| {
        r.method.as_str() == "PUT"
            && r.url.path() == "/v1/me/player/play"
            && r.url.query().unwrap_or("").contains("device_id=kitchen-id")
    });
    assert!(played_on_device, "no Connect play on the Radiobox device");
    let play = api_requests
        .iter()
        .find(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player/play")
        .unwrap();
    let play_body: Value = serde_json::from_slice(&play.body).unwrap_or(Value::Null);
    assert!(
        play_body.to_string().contains("IN_OUR_TIME"),
        "play did not carry the In Our Time show: {play_body}"
    );
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);
}
