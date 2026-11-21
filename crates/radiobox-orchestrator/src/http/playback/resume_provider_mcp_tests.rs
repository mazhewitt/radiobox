//! MCP-adapter tests for `dispatch_resume_provider_mcp` (provider-named
//! resume, task 6.3): envelope shapes + the defensive pause of the
//! outgoing provider on the duck-less MCP path. Provider-routing logic
//! itself is covered in `playback_ops::resume::tests`.
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use radiobox_common::tool_schemas::ResumeProviderTarget;

use crate::config::Config;
use crate::server::{BbcContentKind, LastBbc, ServerState};
use crate::spotify::Provider;

use super::dispatch_resume_provider_mcp;
use super::tests_common::{spotify_state_with_config, test_config};

/// State wired to a wiremock resolver AND a non-degraded Spotify client,
/// starting on `Provider::Spotify`.
async fn dual_state(
    resolver_url: String,
    accounts: &MockServer,
    api: &MockServer,
    dir: &TempDir,
) -> Arc<ServerState> {
    spotify_state_with_config(
        Config {
            resolver_url,
            ..test_config()
        },
        dir,
        accounts,
        api,
    )
    .await
}

#[tokio::test]
async fn missing_target_returns_missing_target_status() {
    let state = ServerState::new(test_config()).expect("state");
    let value = dispatch_resume_provider_mcp(&state, None)
        .await
        .expect("ok envelope");
    assert_eq!(value["action"], "resume_provider");
    assert_eq!(value["status"], "missing_target");
}

/// MCP resume of BBC (warm) defensively pauses the active Spotify session
/// (no listen-window duck on this path) and returns the on-demand envelope.
// spec: playback/provider-named-resume-switches-the-provider
#[tokio::test]
async fn resume_bbc_defensively_pauses_spotify() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "paused"})))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "playing"})))
        .mount(&resolver)
        .await;
    // The defensive pause: Spotify must be paused before BBC resumes.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let state = dual_state(resolver.uri(), &accounts, &api, &dir).await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "The Food Programme".to_string(),
            programme_id: Some("b006qnmr".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: None,
        })
        .await;

    let value = dispatch_resume_provider_mcp(&state, Some(ResumeProviderTarget::Bbc))
        .await
        .expect("ok envelope");
    assert_eq!(value["action"], "resume_provider");
    assert_eq!(value["target"], "bbc");
    assert_eq!(value["outcome"], "bbc_on_demand");
    assert_eq!(value["title"], "The Food Programme");
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
    // Spotify pause expect(1) is verified when `api` drops.
}

#[tokio::test]
async fn resume_spotify_never_played_is_nothing_playing_envelope() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    // last_spotify is None → no API calls expected at all.
    let state = dual_state("http://127.0.0.1:9".to_string(), &accounts, &api, &dir).await;
    state.playback.switch_provider(Provider::Bbc).await;

    let value = dispatch_resume_provider_mcp(&state, Some(ResumeProviderTarget::Spotify))
        .await
        .expect("ok envelope");
    assert_eq!(value["action"], "resume_provider");
    assert_eq!(value["outcome"], "nothing_playing");
    assert_eq!(value["status"], "nothing_playing");
    // No switch on nothing-playing.
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
}
