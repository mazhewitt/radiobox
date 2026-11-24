//! MCP `playback_control` pause / stop / resume while `current_provider ==
//! Spotify` route to the Spotify Web API, never to the resolver. Shares the
//! provider-aware core with the voice skill via
//! `playback_ops::spotify_pause_resume`.
use std::sync::Arc;

use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::config::Config;
use crate::server::ServerState;
use crate::spotify::{ContextKind, DeviceInfo, Provider};

use super::execute_playback_control;
use super::tests_common::{spotify_state_with_config, test_config};

/// Resolver double that fails the test (on drop) if any playback endpoint is hit.
async fn untouchable_resolver() -> MockServer {
    let resolver = MockServer::start().await;
    for (m, p) in [
        ("POST", "/pause"),
        ("POST", "/stop"),
        ("POST", "/unpause"),
        ("GET", "/state"),
    ] {
        Mock::given(method(m))
            .and(path(p))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&resolver)
            .await;
    }
    resolver
}

async fn spotify_current(
    resolver: &MockServer,
    accounts: &MockServer,
    api: &MockServer,
    dir: &TempDir,
) -> Arc<ServerState> {
    let state = spotify_state_with_config(
        Config {
            resolver_url: resolver.uri(),
            ..test_config()
        },
        dir,
        accounts,
        api,
    )
    .await;
    state.playback.switch_provider(Provider::Spotify).await;
    state
}

/// Pause and stop go to the account's active Spotify session: the request
/// carries no device id, even though an earlier play told the client the
/// Radiobox device's id (Maz, 2026-11-24: "stop" stops the music wherever it
/// is playing). Only the wake-word pause is aimed at the Radiobox.
async fn assert_pause_hits_spotify(action: PlaybackControlRequestAction, name: &str) {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = untouchable_resolver().await;
    for p in ["/v1/me/player", "/v1/me/player/play"] {
        Mock::given(method("PUT"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(204))
            .mount(&api)
            .await;
    }
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .and(|req: &Request| req.url.query().is_none())
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let state = spotify_current(&resolver, &accounts, &api, &dir).await;
    let radiobox = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: false,
    };
    state
        .spotify_client
        .play_context("spotify:album:ALB1", &ContextKind::Album, &radiobox)
        .await
        .expect("an earlier play on the Radiobox device");
    let value = execute_playback_control(&state, action)
        .await
        .expect("spotify pause ok");
    assert_eq!(value["action"], name);
    assert_eq!(value["provider"], "spotify");
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);
    api.verify().await;
    resolver.verify().await;
}

// spec: playback/pause-while-current-provider-is-spotify-hits-spotify-web-api
#[tokio::test]
async fn mcp_pause_on_spotify_hits_web_api_not_resolver() {
    assert_pause_hits_spotify(PlaybackControlRequestAction::Pause, "pause").await;
}

// spec: playback/stop-while-current-provider-is-spotify-maps-to-pause
#[tokio::test]
async fn mcp_stop_on_spotify_maps_to_web_api_pause() {
    assert_pause_hits_spotify(PlaybackControlRequestAction::Stop, "stop").await;
}

/// Also carries commit 4f009538's invariant: bare resume leaves
/// `current_provider` alone.
// spec: playback/resume-while-current-provider-is-spotify-hits-spotify-web-api
#[tokio::test]
async fn mcp_resume_on_spotify_hits_web_api_play_with_no_body() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = untouchable_resolver().await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(|req: &Request| req.body.is_empty())
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let state = spotify_current(&resolver, &accounts, &api, &dir).await;
    let value = execute_playback_control(&state, PlaybackControlRequestAction::Resume)
        .await
        .expect("spotify resume ok");
    assert_eq!(value["action"], "resume");
    assert_eq!(value["provider"], "spotify");
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);
    api.verify().await;
    resolver.verify().await;
}

/// A Spotify Web API failure surfaces as an `ok:false` envelope carrying the
/// shipped error kind (not a resolver call).
#[tokio::test]
async fn mcp_pause_on_spotify_device_missing_is_an_error() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = untouchable_resolver().await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;

    let state = spotify_current(&resolver, &accounts, &api, &dir).await;
    let err = execute_playback_control(&state, PlaybackControlRequestAction::Pause)
        .await
        .expect_err("device missing");
    assert!(
        format!("{err:?}").contains("spotify_device_not_found"),
        "got {err:?}"
    );
    resolver.verify().await;
}
