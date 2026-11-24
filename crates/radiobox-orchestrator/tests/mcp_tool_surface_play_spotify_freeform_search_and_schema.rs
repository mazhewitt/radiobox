//! mcp-tool-surface: `play_spotify` over MCP. Its served schema (query and
//! heard_text, no Spotify-internal parameters), and a freeform query that
//! searches, picks the exact artist match, finds the Radiobox device and
//! plays the chosen context there, answering without any stream URL.
//!
//! The Spotify accounts service and Web API are wiremocks; every API request
//! is read back.

use axum::http::StatusCode;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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

fn base_config() -> Config {
    Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        ..Config::test_default()
    }
}

// spec: mcp-tool-surface/play-spotify-schema-declares-query-and-heard-text
#[tokio::test]
async fn play_spotify_schema_declares_heard_text_required_optional_fields_and_no_spotify_internals() {
    let base = spawn_router(base_config()).await;
    let served: Vec<Value> = reqwest::get(format!("{base}/mcp/tools"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let canonical = radiobox_common::skill_prompts::play_spotify_schema();
    let entry = served
        .iter()
        .find(|t| t["function"]["name"] == "play_spotify")
        .expect("play_spotify is served");
    for schema in [entry, &canonical] {
        let params = &schema["function"]["parameters"];
        let props = params["properties"].as_object().expect("properties object");
        let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "album", "artist", "episode", "genre", "heard_text", "playlist", "query", "show",
                "track", "year"
            ],
            "declared parameters (nothing Spotify-internal such as context_uri or device_id)"
        );
        for (key, prop) in props {
            assert_eq!(prop["type"], "string", "{key} must be a string");
        }
        assert_eq!(params["required"], json!(["heard_text"]));
        let query = props["query"]["description"]
            .as_str()
            .expect("query description")
            .to_lowercase();
        assert!(
            query.contains("freeform fallback") && query.contains("no structured field"),
            "query is described as a freeform fallback: {query}"
        );
    }
}

async fn mount_spotify(accounts: &MockServer, api: &MockServer) {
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": [
                {"uri": "spotify:artist:BEATLESTRIBUTE", "name": "The Beatles Tribute Band",
                 "popularity": 90},
                {"uri": "spotify:artist:BEATLES", "name": "The Beatles", "popularity": 80}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:ABBEY", "name": "Abbey Road"}
            ]},
            "playlists": {"items": [
                {"uri": "spotify:playlist:THISIS", "name": "This Is The Beatles",
                 "owner": {"id": "spotify"}}
            ]}
        })))
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": "other-id", "name": "Living Room", "is_active": true, "type": "Speaker"},
            {"id": "radiobox-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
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

fn query_param(r: &wiremock::Request, key: &str) -> Option<String> {
    r.url
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn assert_no_stream_url(v: &Value, envelope: &Value) {
    match v {
        Value::Object(map) => {
            for (k, c) in map {
                let k = k.to_lowercase();
                assert!(
                    !(k.contains("stream") || k.contains("url")),
                    "stream-URL field `{k}`: {envelope}"
                );
                assert_no_stream_url(c, envelope);
            }
        }
        Value::Array(items) => items.iter().for_each(|c| assert_no_stream_url(c, envelope)),
        Value::String(s) => assert!(!s.contains("://"), "URL value `{s}`: {envelope}"),
        _ => {}
    }
}

// spec: mcp-tool-surface/play-spotify-searches-and-plays-an-album-or-playlist
#[tokio::test]
async fn play_spotify_freeform_query_searches_picks_exact_artist_and_plays_on_radiobox_device() {
    let dir = TempDir::new().unwrap();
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
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_spotify(&accounts, &api).await;
    let mut cfg = base_config();
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();
    let base = spawn_router(cfg).await;

    let r = reqwest::Client::new()
        .post(format!("{base}/mcp/tools/play_spotify"))
        .json(&json!({ "query": "the Beatles", "heard_text": "play the Beatles on Spotify" }))
        .send()
        .await
        .unwrap();
    let status = r.status();
    let envelope = r.json::<Value>().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{envelope}");

    let requests = api.received_requests().await.unwrap_or_default();
    let searches: Vec<&wiremock::Request> = requests
        .iter()
        .filter(|r| r.method.as_str() == "GET" && r.url.path() == "/v1/search")
        .collect();
    assert_eq!(searches.len(), 1, "one freeform search: {searches:?}");
    assert_eq!(
        query_param(searches[0], "type").as_deref(),
        Some("artist,album,playlist")
    );
    assert_eq!(query_param(searches[0], "limit").as_deref(), Some("5"));
    assert_eq!(query_param(searches[0], "q").as_deref(), Some("the Beatles"));
    assert!(
        requests
            .iter()
            .any(|r| r.method.as_str() == "GET" && r.url.path() == "/v1/me/player/devices"),
        "the Radiobox device was looked up"
    );
    let plays: Vec<&wiremock::Request> = requests
        .iter()
        .filter(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player/play")
        .collect();
    assert_eq!(plays.len(), 1, "one play: {plays:?}");
    assert_eq!(query_param(plays[0], "device_id").as_deref(), Some("radiobox-id"));
    let play_body: Value = serde_json::from_slice(&plays[0].body).expect("play body");
    assert_eq!(play_body["context_uri"], json!("spotify:artist:BEATLES"));

    assert_eq!(envelope["ok"], json!(true));
    assert_eq!(envelope["tool"], json!("play_spotify"));
    assert_eq!(envelope["error"], Value::Null);
    let result = &envelope["result"];
    assert_eq!(result["context_type"], json!("artist"));
    assert_eq!(result["context_uri"], json!("spotify:artist:BEATLES"));
    assert_eq!(result["context_name"], json!("The Beatles"));
    assert_eq!(result["device_name"], json!("Radiobox"));
    assert_eq!(result["state"], json!("playing"));
    assert_eq!(result["heard_text"], json!("play the Beatles on Spotify"));
    assert_no_stream_url(&envelope, &envelope);
}
