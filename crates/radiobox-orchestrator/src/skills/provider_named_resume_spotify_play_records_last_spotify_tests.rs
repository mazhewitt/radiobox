//! Provider-named resume: a successful `play_spotify` dispatch records the
//! per-provider `last_spotify` memory (context URI, kind, name) with no
//! stored position. Drives the real `resolve_and_play` composition through
//! [`dispatch_play_spotify`] against a wiremock Spotify (accounts + Web API),
//! the same harness shape as `spotify_bare_play_tests.rs`.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::server::{LastSpotify, ServerState};
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use crate::spotify::ContextKind;
use radiobox_voice::skill::IntentVia;
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

async fn spotify_ctx(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    last_spotify: Option<LastSpotify>,
) -> OrchestratorContext {
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        serde_json::to_string(&json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        }))
        .unwrap(),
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

    let spotify_client = Arc::new(
        crate::spotify::SpotifyClient::from_token_file(token_path)
            .with_endpoints(accounts.uri(), api.uri()),
    );

    let config = Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        spotify_token_path: dir.path().join("spotify-token-unused.json"),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        shelly_credentials: None,
        ..Config::test_default()
    };
    let base = ServerState::new(config).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client;
    inner.playback.seed_last_spotify_for_test(last_spotify);
    OrchestratorContext::new(Arc::new(inner))
}

/// WHEN a `play_spotify` dispatch succeeds, THEN `last_spotify` holds the
/// played context's URI, kind and name, AND its `position_ms` is unset —
/// even when an older record carried a stored position.
// spec: provider-named-resume/successful-spotify-play-records-last-spotify
#[tokio::test]
async fn successful_play_spotify_records_last_spotify_uri_kind_name_without_position() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}
            ]}
        })))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    // A stale earlier record with a stored position: the new play must
    // replace it and must not carry a position forward.
    let stale = LastSpotify {
        uri: "spotify:album:OLD".to_string(),
        kind: ContextKind::Album,
        name: "Old Album".to_string(),
        position_ms: Some(123_456),
    };
    let ctx = spotify_ctx(&dir, &accounts, &api, Some(stale)).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: Some("running up that hill".to_string()),
            album: None,
            artist: None,
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play running up that hill on spotify".to_string(),
    };

    let outcome = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("play_spotify dispatch must succeed");
    assert_eq!(outcome.result["state"], "playing");

    let last = ctx
        .state
        .playback
        .last_spotify()
        .await
        .expect("a successful play_spotify must record last_spotify");
    assert_eq!(last.uri, "spotify:track:RUTH");
    assert_eq!(last.kind, ContextKind::Track);
    assert_eq!(last.name, "Running Up That Hill");
    assert_eq!(last.position_ms, None);
}
