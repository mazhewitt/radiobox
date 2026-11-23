//! Spotify playback: the genre/mood and named-playlist turns, end to end.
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
use wiremock::matchers::{method, path};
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
async fn mount_spotify(accounts: &MockServer, api: &MockServer, search_body: Value) {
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
    /// `(device_id, body)` of every `PUT /v1/me/player/play`.
    plays: Vec<(Option<String>, Value)>,
}

async fn run_turn(utterance: &str, llm_arguments: Value, search_body: Value) -> Turn {
    let _guard = env_guard();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_spotify(&accounts, &api, search_body).await;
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
    let chats = chats.lock().unwrap().clone();
    Turn {
        chats,
        searches,
        plays,
    }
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

/// The turn's LLM calls are the Spotify skill's scoped extraction only, and
/// it was handed the user's utterance.
fn assert_scoped_extraction_of(turn: &Turn, utterance: &str) {
    assert!(!turn.chats.is_empty(), "no scoped LLM extraction call was made");
    for chat in &turn.chats {
        assert_eq!(tool_names(chat), vec!["play_spotify".to_string()], "chat: {chat}");
        assert!(
            chat.to_string().contains(utterance),
            "scoped call did not carry the utterance: {chat}"
        );
    }
}

// spec: spotify-playback/user-asks-to-play-a-genre-or-mood
#[tokio::test]
async fn genre_and_year_turn_searches_track_album_filters_and_plays_top_album_else_top_track() {
    let utterance = "put on some jazz from the 60s on Spotify";
    let llm = json!({ "genre": "jazz", "year": "1960-1969", "heard_text": utterance });

    // An album in the response wins over the (earlier-listed) top track.
    let turn = run_turn(
        utterance,
        llm.clone(),
        json!({
            "tracks": {"items": [{"uri": "spotify:track:TRK1", "name": "So What"}]},
            "albums": {"items": [
                {"uri": "spotify:album:ALB1", "name": "Kind of Blue"},
                {"uri": "spotify:album:ALB2", "name": "Time Out"}
            ]}
        }),
    )
    .await;
    assert_scoped_extraction_of(&turn, utterance);
    assert_eq!(
        turn.searches,
        vec![("track,album".to_string(), "genre:jazz year:1960-1969".to_string())]
    );
    assert_eq!(
        turn.plays,
        vec![(
            Some("kitchen-id".to_string()),
            json!({ "context_uri": "spotify:album:ALB1" })
        )],
        "top album plays on the librespot device"
    );

    // No album in the response: the top track plays instead.
    let turn = run_turn(
        utterance,
        llm,
        json!({
            "tracks": {"items": [
                {"uri": "spotify:track:TRK1", "name": "So What"},
                {"uri": "spotify:track:TRK2", "name": "Take Five"}
            ]},
            "albums": {"items": []}
        }),
    )
    .await;
    assert_scoped_extraction_of(&turn, utterance);
    assert_eq!(
        turn.searches,
        vec![("track,album".to_string(), "genre:jazz year:1960-1969".to_string())]
    );
    assert_eq!(
        turn.plays,
        vec![(
            Some("kitchen-id".to_string()),
            json!({ "uris": ["spotify:track:TRK1"] })
        )],
        "with no album the top track plays on the librespot device"
    );
}

// spec: spotify-playback/user-asks-to-play-a-named-playlist
#[tokio::test]
async fn named_playlist_turn_prefers_spotify_owned_else_top_playlist_and_plays_its_context() {
    let utterance = "play release radar on Spotify";
    let llm = json!({ "playlist": "release radar", "heard_text": utterance });

    // The Spotify-owned playlist wins even when it is not listed first.
    let turn = run_turn(
        utterance,
        llm.clone(),
        json!({
            "playlists": {"items": [
                {"uri": "spotify:playlist:FANMADE", "name": "release radar copy", "owner": {"id": "someuser"}},
                {"uri": "spotify:playlist:OFFICIAL", "name": "Release Radar", "owner": {"id": "spotify"}}
            ]}
        }),
    )
    .await;
    assert_scoped_extraction_of(&turn, utterance);
    assert_eq!(
        turn.searches,
        vec![("playlist".to_string(), "release radar".to_string())]
    );
    assert_eq!(
        turn.plays,
        vec![(
            Some("kitchen-id".to_string()),
            json!({ "context_uri": "spotify:playlist:OFFICIAL" })
        )]
    );

    // No Spotify-owned playlist: the top playlist by any owner plays.
    let turn = run_turn(
        utterance,
        llm,
        json!({
            "playlists": {"items": [
                {"uri": "spotify:playlist:FIRST", "name": "release radar mix", "owner": {"id": "alice"}},
                {"uri": "spotify:playlist:SECOND", "name": "radar", "owner": {"id": "bob"}}
            ]}
        }),
    )
    .await;
    assert_scoped_extraction_of(&turn, utterance);
    assert_eq!(
        turn.searches,
        vec![("playlist".to_string(), "release radar".to_string())]
    );
    assert_eq!(
        turn.plays,
        vec![(
            Some("kitchen-id".to_string()),
            json!({ "context_uri": "spotify:playlist:FIRST" })
        )]
    );
}
