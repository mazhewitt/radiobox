//! Playback: a successful Spotify dispatch sets `current_provider` and the
//! turn's activations-buffer entry records `current_provider = spotify`.
//!
//! Drives `/listen` end to end: the Ollama stub returns a
//! `play_spotify(query="jazz")` tool call, the Spotify Web API is a
//! wiremock answering 204 to transfer + play, and the activation writer
//! lands the turn's record in a temp dir.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Poll (bounded) until the activation writer lands a `<stem>.json`.
async fn await_activation_json(dir: &std::path::Path) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
            while let Some(e) = rd.next_entry().await.expect("entry") {
                let name = e.file_name().into_string().unwrap();
                if name.ends_with(".json") {
                    let bytes = tokio::fs::read(e.path()).await.expect("read json");
                    return serde_json::from_slice(&bytes).expect("parse json");
                }
            }
        }
        assert!(std::time::Instant::now() < deadline, "activation record never written");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

async fn mount_spotify_success(accounts: &MockServer, api: &MockServer) {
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
            "playlists": {"items": [
                {"uri": "spotify:playlist:JAZZ", "name": "Jazz Classics"}
            ]},
            "artists": {"items": []},
            "albums": {"items": []},
            "tracks": {"items": []},
            "shows": {"items": []}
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
        .expect(1)
        .mount(api)
        .await;
}

// spec: playback/successful-spotify-dispatch-sets-current-provider
#[tokio::test]
async fn successful_spotify_dispatch_sets_current_provider_and_activation_records_it() {
    let _guard = env_guard();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_spotify_success(&accounts, &api).await;
    let ollama = spawn_ollama_returning_tool("play_spotify", json!({ "query": "jazz", "heard_text": "play jazz on spotify" })).await;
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
    let act_dir = tmp.path().join("activations");
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api.uri();
    cfg.activations_enabled = true;
    cfg.activations_dir = act_dir.clone();

    let state = ServerState::new(cfg).expect("server state");
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
    let app = router(state.clone());

    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-spotify-provider",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(status, StatusCode::OK, "body: {}", String::from_utf8_lossy(&body));

    // THEN current_provider is Spotify.
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);

    // AND the activation entry for this turn records current_provider = spotify.
    let parsed = await_activation_json(&act_dir).await;
    assert_eq!(parsed["intent"]["command"], json!("play_spotify"));
    assert_eq!(parsed["outcome"], json!("success"));
    assert_eq!(parsed["routing"]["current_provider"], json!("spotify"));
}
