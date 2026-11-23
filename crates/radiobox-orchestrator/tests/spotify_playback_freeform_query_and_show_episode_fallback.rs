//! Spotify playback: the freeform no-fields turn and the show turn whose
//! episode lookup fails, end to end.
//!
//! Drives `/say` with an utterance that claims Spotify. The Ollama stub
//! answers the Spotify skill's scoped extraction (tools = [play_spotify])
//! with the structured fields the scoped prompt asks for; the Spotify Web
//! API is a wiremock that records every request, so the test reads back the
//! search `type=` / `q=` and the `PUT /v1/me/player/play` body and device.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Ollama stub that records every `/api/chat` body and answers with
/// `play_spotify(<arguments>)`.
async fn spawn_recording_spotify_ollama(arguments: Value) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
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
                let arguments = arguments.clone();
                async move {
                    seen.lock().unwrap().push(body);
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": { "name": "play_spotify", "arguments": arguments }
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

/// Token refresh, any search answered with `search_body`, the Radiobox
/// device, a 204 transfer and a 204 play.
async fn mount_spotify(
    accounts: &MockServer,
    api: &MockServer,
    search_body: Value,
    episodes: Option<ResponseTemplate>,
) {
    if let Some(episodes) = episodes {
        Mock::given(method("GET"))
            .and(path_regex(r"^/v1/shows/[^/]+/episodes$"))
            .respond_with(episodes)
            .mount(api)
            .await;
    }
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
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body))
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

/// What one turn did, read back from the stubs.
struct Turn {
    /// Every scoped-LLM chat request body.
    chats: Vec<Value>,
    /// `(type, q)` of every `GET /v1/search`, in order.
    searches: Vec<(String, String)>,
    /// Path of every `GET /v1/shows/<id>/episodes`.
    episode_lookups: Vec<String>,
    /// `(device_id, body)` of every `PUT /v1/me/player/play`.
    plays: Vec<(Option<String>, Value)>,
}

async fn run_turn(
    utterance: &str,
    llm_arguments: Value,
    search_body: Value,
    episodes: Option<ResponseTemplate>,
) -> Turn {
    let _guard = env_guard();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_spotify(&accounts, &api, search_body, episodes).await;
    let (ollama, chats) = spawn_recording_spotify_ollama(llm_arguments).await;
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
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();

    let state = ServerState::new(cfg).expect("server state");
    let (status, body) = post_say_text(router(state), utterance).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let requests = api.received_requests().await.unwrap_or_default();
    let query = |r: &wiremock::Request, key: &str| {
        r.url
            .query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    let searches = requests
        .iter()
        .filter(|r| r.method.as_str() == "GET" && r.url.path() == "/v1/search")
        .map(|r| {
            (
                query(r, "type").unwrap_or_default(),
                query(r, "q").unwrap_or_default(),
            )
        })
        .collect();
    let plays = requests
        .iter()
        .filter(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player/play")
        .map(|r| {
            (
                query(r, "device_id"),
                serde_json::from_slice(&r.body).unwrap_or(Value::Null),
            )
        })
        .collect();
    let episode_lookups = requests
        .iter()
        .filter(|r| r.method.as_str() == "GET" && r.url.path().starts_with("/v1/shows/"))
        .map(|r| r.url.path().to_string())
        .collect();
    let chats = chats.lock().unwrap().clone();
    Turn {
        chats,
        searches,
        episode_lookups,
        plays,
    }
}

/// The scoped LLM call was the Spotify skill's extraction (tools =
/// [play_spotify]) and carried the user's utterance.
fn assert_scoped_extraction_of(turn: &Turn, utterance: &str) {
    assert!(!turn.chats.is_empty(), "no scoped LLM extraction call was made");
    for chat in &turn.chats {
        let names: Vec<&str> = chat["tools"]
            .as_array()
            .map(|t| t.iter().filter_map(|t| t["function"]["name"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(names, vec!["play_spotify"], "chat: {chat}");
        assert!(
            chat.to_string().contains(utterance),
            "scoped call did not carry the utterance: {chat}"
        );
    }
}

fn playlist(uri: &str, name: &str, owner: &str) -> Value {
    json!({ "uri": uri, "name": name, "owner": { "id": owner } })
}

// spec: spotify-playback/scoped-llm-emits-no-structured-fields-fallback-to-freeform-query
#[tokio::test]
async fn freeform_only_turn_searches_without_show_and_plays_legacy_heuristic_pick() {
    let utterance = "play that obscure thing on Spotify";
    let llm = json!({ "query": "that obscure thing", "heard_text": utterance });

    // (search response, expected context played) — one row per rung of the
    // legacy heuristic, each response also carrying the lower rungs.
    let cases = [
        (
            json!({
                "artists": {"items": [
                    {"uri": "spotify:artist:OTHER", "name": "Somebody Else"},
                    {"uri": "spotify:artist:EXACT", "name": "That Obscure Thing"}
                ]},
                "albums": {"items": [{"uri": "spotify:album:ALB", "name": "An Album"}]},
                "playlists": {"items": [playlist("spotify:playlist:OFFICIAL", "Mix", "spotify")]}
            }),
            "spotify:artist:EXACT",
        ),
        (
            json!({
                "artists": {"items": [{"uri": "spotify:artist:OTHER", "name": "Somebody Else"}]},
                "albums": {"items": [{"uri": "spotify:album:ALB", "name": "An Album"}]},
                "playlists": {"items": [
                    playlist("spotify:playlist:FAN", "Fan mix", "alice"),
                    playlist("spotify:playlist:OFFICIAL", "Mix", "spotify")
                ]}
            }),
            "spotify:playlist:OFFICIAL",
        ),
        (
            json!({
                "artists": {"items": []},
                "albums": {"items": [
                    {"uri": "spotify:album:ALB", "name": "An Album"},
                    {"uri": "spotify:album:ALB2", "name": "Another"}
                ]},
                "playlists": {"items": [playlist("spotify:playlist:FAN", "Fan mix", "alice")]}
            }),
            "spotify:album:ALB",
        ),
        (
            json!({
                "artists": {"items": []},
                "albums": {"items": []},
                "playlists": {"items": [
                    playlist("spotify:playlist:FAN", "Fan mix", "alice"),
                    playlist("spotify:playlist:FAN2", "Other mix", "bob")
                ]}
            }),
            "spotify:playlist:FAN",
        ),
    ];
    for (search_body, expected) in cases {
        let turn = run_turn(utterance, llm.clone(), search_body, None).await;
        assert_scoped_extraction_of(&turn, utterance);
        assert_eq!(
            turn.searches,
            vec![("artist,album,playlist".to_string(), "that obscure thing".to_string())],
            "expected pick {expected}"
        );
        assert!(
            turn.searches.iter().all(|(t, _)| !t.split(',').any(|t| t == "show")),
            "freeform fallback must not search type=show: {:?}",
            turn.searches
        );
        assert_eq!(
            turn.plays,
            vec![(Some("kitchen-id".to_string()), json!({ "context_uri": expected }))],
            "legacy heuristic pick plays on the librespot device"
        );
    }
}

// spec: spotify-playback/episode-lookup-failure-falls-back-to-the-show-context
#[tokio::test]
async fn show_turn_whose_episode_lookup_fails_or_is_empty_plays_the_show_context() {
    let utterance = "play hard fork on Spotify";
    let llm = json!({ "show": "hard fork", "heard_text": utterance });
    let search_body = json!({
        "shows": {"items": [{"uri": "spotify:show:HARDFORK", "name": "Hard Fork"}]}
    });

    let lookups = [
        ("5xx", ResponseTemplate::new(500)),
        ("empty", ResponseTemplate::new(200).set_body_json(json!({ "items": [] }))),
    ];
    for (label, episodes) in lookups {
        let turn = run_turn(utterance, llm.clone(), search_body.clone(), Some(episodes)).await;
        assert_eq!(
            turn.searches,
            vec![("show".to_string(), "hard fork".to_string())],
            "{label}"
        );
        assert!(
            !turn.episode_lookups.is_empty()
                && turn
                    .episode_lookups
                    .iter()
                    .all(|p| p == "/v1/shows/HARDFORK/episodes"),
            "{label}: the episode lookup was attempted for the resolved show: {:?}",
            turn.episode_lookups
        );
        assert_eq!(
            turn.plays,
            vec![(
                Some("kitchen-id".to_string()),
                json!({ "context_uri": "spotify:show:HARDFORK" })
            )],
            "{label}: lookup failure falls back to the show context on the librespot device"
        );
    }
}
