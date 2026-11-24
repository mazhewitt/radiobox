//! Spotify playback, end to end through `/say`:
//! - an album "by" an artist searches `type=album` with quoted field
//!   filters and plays the top album on the librespot device;
//! - "skip" with no active Spotify session (Web API 404) is a failure
//!   envelope naming `spotify_no_active_session`, spoken as an error;
//! - a `podcast` turn whose Spotify show search is empty speaks the
//!   no-results sentence and never reaches the BBC resolver.
//!
//! Spotify (accounts + Web API), Piper and the resolver are wiremock
//! servers that record every request; the Ollama stub answers the Spotify
//! skill's scoped extraction with fixed `play_spotify` arguments.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::{Provider, SpotifyClient, SpotifyError};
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

/// The mocks every turn shares: token refresh, the Radiobox device, a 204
/// transfer and a 204 play, and a Piper that accepts `/speak`.
async fn mount_common(accounts: &MockServer, api: &MockServer, piper: &MockServer) {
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
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 1000, "audio_out": "default",
            "voice": "en_GB-northern_english_male-medium", "chars": 10,
        })))
        .mount(piper)
        .await;
}

struct Rig {
    _dir: tempfile::TempDir,
    api: MockServer,
    piper: MockServer,
    resolver: MockServer,
    state: Arc<ServerState>,
}

/// State wired to the mocks above; `provider` seeds the current provider.
async fn rig(accounts: MockServer, api: MockServer, provider: Option<Provider>) -> Rig {
    let piper = MockServer::start().await;
    let resolver = MockServer::start().await;
    mount_common(&accounts, &api, &piper).await;

    let dir = tempfile::TempDir::new().expect("tempdir");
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
    let mut cfg = config_with_tts_satellite(&piper.uri(), &piper.uri());
    cfg.dry_run = false;
    cfg.tts_timeout_secs = 5;
    cfg.resolver_url = resolver.uri();
    cfg.spotify_token_path = token_path.clone();
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();

    let base = ServerState::new(cfg).expect("server state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc refs"));
    inner.spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );
    if let Some(p) = provider {
        inner.playback.seed_provider_for_test(p);
    }
    Rig { _dir: dir, api, piper, resolver, state: Arc::new(inner) }
}

fn query(r: &wiremock::Request, key: &str) -> Option<String> {
    r.url
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn requests_to(api: &MockServer, verb: &str, p: &str) -> Vec<wiremock::Request> {
    api.received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.method.as_str() == verb && r.url.path() == p)
        .collect()
}

async fn spoken_texts(piper: &MockServer) -> Vec<String> {
    requests_to(piper, "POST", "/speak")
        .await
        .iter()
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .filter_map(|b| b["text"].as_str().map(str::to_string))
        .collect()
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

// spec: spotify-playback/user-asks-to-play-an-album-by-a-specific-artist
#[tokio::test]
async fn album_by_artist_turn_searches_quoted_album_and_artist_and_plays_top_album_on_device() {
    let _guard = env_guard();
    let utterance = "play the white album by the beatles on Spotify";
    let (ollama, chats) = spawn_recording_spotify_ollama(json!({
        "album": "white album", "artist": "the beatles", "heard_text": utterance
    }))
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "albums": {"items": [
                {"uri": "spotify:album:WHITE", "name": "The Beatles (White Album)"},
                {"uri": "spotify:album:OTHER", "name": "White Album Covers"}
            ]}
        })))
        .mount(&api)
        .await;
    let rig = rig(accounts, api, None).await;

    let (status, body) = post_say_text(router(rig.state.clone()), utterance).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // THEN the scoped LLM extraction (play_spotify only) carried the utterance.
    let chats = chats.lock().unwrap().clone();
    assert!(!chats.is_empty(), "no scoped LLM extraction call was made");
    for chat in &chats {
        assert_eq!(tool_names(chat), vec!["play_spotify".to_string()], "chat: {chat}");
        assert!(chat.to_string().contains(utterance), "chat: {chat}");
    }

    // AND one album search with both field values quoted.
    let searches: Vec<(String, String)> = requests_to(&rig.api, "GET", "/v1/search")
        .await
        .iter()
        .map(|r| (query(r, "type").unwrap_or_default(), query(r, "q").unwrap_or_default()))
        .collect();
    assert_eq!(
        searches,
        vec![(
            "album".to_string(),
            "album:\"white album\" artist:\"the beatles\"".to_string()
        )]
    );

    // AND the top album plays as a context on the librespot device.
    let plays: Vec<(Option<String>, Value)> = requests_to(&rig.api, "PUT", "/v1/me/player/play")
        .await
        .iter()
        .map(|r| {
            (
                query(r, "device_id"),
                serde_json::from_slice(&r.body).unwrap_or(Value::Null),
            )
        })
        .collect();
    assert_eq!(
        plays,
        vec![(
            Some("kitchen-id".to_string()),
            json!({ "context_uri": "spotify:album:WHITE" })
        )]
    );
}

// spec: spotify-playback/skip-with-no-active-session-surfaces-a-typed-error
#[tokio::test]
async fn skip_with_no_active_spotify_session_is_typed_failure_envelope_with_spoken_error() {
    let _guard = env_guard();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/me/player/next"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;
    let rig = rig(accounts, api, Some(Provider::Spotify)).await;

    // WHEN next() is called with no active session, THEN the Web API
    // answers 404 AND next() returns NoActiveSession.
    let direct = rig.state.spotify_client.next().await;
    assert!(
        matches!(direct, Err(SpotifyError::NoActiveSession)),
        "404 on next must map to NoActiveSession, got {direct:?}"
    );
    assert_eq!(requests_to(&rig.api, "POST", "/v1/me/player/next").await.len(), 1);

    // AND a voice skip is a failure envelope naming the typed cause, with
    // the sentence spoken as the error, not carried as a confirmation.
    let (_status, body) = post_say_text(router(rig.state.clone()), "skip").await;
    assert_eq!(
        requests_to(&rig.api, "POST", "/v1/me/player/next").await.len(),
        2,
        "voice skip must hit the Spotify next endpoint: {body}"
    );
    assert_eq!(body["ok"], json!(false), "body: {body}");
    assert!(
        body["error"].to_string().contains("spotify_no_active_session"),
        "error must name spotify_no_active_session: {body}"
    );
    assert!(
        !body
            .get("confirmation")
            .map(|c| c.to_string().contains("nothing's playing"))
            .unwrap_or(false),
        "the sentence must not travel in confirmation: {body}"
    );
    assert_eq!(
        spoken_texts(&rig.piper).await,
        vec!["nothing's playing on Spotify".to_string()]
    );
}

// spec: spotify-playback/zero-spotify-search-results-does-not-fall-back-to-bbc
#[tokio::test]
async fn podcast_turn_with_zero_spotify_shows_speaks_no_results_and_never_reaches_bbc() {
    let _guard = env_guard();
    let utterance = "play the foobar podcast";
    let (ollama, _chats) = spawn_recording_spotify_ollama(json!({
        "show": "foobar", "heard_text": utterance
    }))
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "shows": {"items": []}
        })))
        .mount(&api)
        .await;
    let rig = rig(accounts, api, None).await;

    let (_status, body) = post_say_text(router(rig.state.clone()), utterance).await;

    // WHEN the show search returns zero shows ...
    let searches: Vec<(String, String)> = requests_to(&rig.api, "GET", "/v1/search")
        .await
        .iter()
        .map(|r| (query(r, "type").unwrap_or_default(), query(r, "q").unwrap_or_default()))
        .collect();
    assert!(!searches.is_empty(), "no Spotify search was made: {body}");
    assert!(
        searches.iter().all(|(t, q)| t == "show" && q.contains("foobar")),
        "searches: {searches:?}"
    );

    // THEN the no-results sentence is spoken ...
    assert_eq!(
        spoken_texts(&rig.piper).await,
        vec!["I couldn't find anything for foobar on Spotify.".to_string()],
        "body: {body}"
    );
    // AND nothing plays, AND the BBC resolver (play_audio, podcasts.yaml)
    // is never consulted.
    assert!(requests_to(&rig.api, "PUT", "/v1/me/player/play").await.is_empty());
    let resolver_requests = rig.resolver.received_requests().await.unwrap_or_default();
    assert!(
        resolver_requests.is_empty(),
        "resolver was consulted: {resolver_requests:?}"
    );
}
