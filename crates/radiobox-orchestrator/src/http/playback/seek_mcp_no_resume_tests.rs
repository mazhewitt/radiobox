//! Row H guard (`openspec/changes/resolver-playback-pause-and-respawn-fixes`,
//! task 8.4; `playback` scenario "An MCP seek leaves pause alone"). The voice
//! skills resume after a successful seek; an MCP/agent seek through
//! `http/playback` does exactly what it says: no resolver `/unpause`, no
//! Spotify resume, and a user stop is kept.
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::tests_common::{bbc_state_with_resolver, spotify_state_with_config, test_config};
use super::{execute_playback_control_with_delta, PlaybackControlRequestAction};
use crate::config::Config;
use crate::conversation::PlaybackIntent;
use crate::resolve::contract;

async fn requests(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect()
}

// spec: playback/an-mcp-seek-leaves-pause-alone
#[tokio::test]
async fn mcp_bbc_seek_sends_no_unpause_and_keeps_the_user_stop() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("seek/on-demand")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .expect(0)
        .mount(&resolver)
        .await;
    let state = bbc_state_with_resolver(resolver.uri());
    state.conversation.note_user_stopped().await;

    let value = execute_playback_control_with_delta(
        &state,
        PlaybackControlRequestAction::SeekRelative,
        Some(-30),
        None,
    )
    .await
    .expect("MCP seek succeeds");

    assert_eq!(value["status"], "seeked");
    assert_eq!(
        requests(&resolver).await,
        vec!["GET /state".to_string(), "POST /seek".to_string()]
    );
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped
    );
}

#[tokio::test]
async fn mcp_spotify_seek_sends_no_spotify_resume_and_keeps_the_user_stop() {
    let (dir, accounts, api, resolver) = (
        TempDir::new().unwrap(),
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    );
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "progress_ms": 60000,
            "item": { "name": "Track", "duration_ms": 180000, "artists": [{"name": "Artist"}] }
        })))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;
    let cfg = Config {
        resolver_url: resolver.uri(),
        ..test_config()
    };
    let state = spotify_state_with_config(cfg, &dir, &accounts, &api).await;
    state.conversation.note_user_stopped().await;

    let value = execute_playback_control_with_delta(
        &state,
        PlaybackControlRequestAction::SeekRelative,
        Some(-30),
        None,
    )
    .await
    .expect("MCP seek succeeds");

    assert_eq!(value["provider"], "spotify");
    assert_eq!(requests(&resolver).await, Vec::<String>::new());
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped
    );
}
