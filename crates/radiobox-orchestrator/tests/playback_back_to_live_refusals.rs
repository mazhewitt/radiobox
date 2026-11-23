//! playback: "back to live" refusals. Each test drives both adapters over
//! the same state: the MCP `playback_control` tool through the production
//! router (the response envelope) and the voice `PlaybackControlSkill`
//! (the spoken confirmation). Wiremock stand-ins record every resolver and
//! Spotify Web API request, so a refusal can be shown to make no seek.

mod http_common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, PlaybackControlSkill};
use radiobox_orchestrator::spotify::Provider;
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config(resolver_url: String, spotify_api_base: String) -> Config {
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver_url;
    cfg.subsystems.spotify_api_base = spotify_api_base;
    cfg
}

async fn resolver_reporting(state_case: &str) -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract(state_case)))
        .mount(&resolver)
        .await;
    resolver
}

/// POST `{ "action": "back_to_live" }` to the MCP playback_control tool
/// (with the `heard_text` every MCP tool call carries).
async fn mcp_back_to_live(state: Arc<ServerState>) -> Value {
    let request = Request::builder()
        .method("POST")
        .uri("/mcp/tools/playback_control")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "action": "back_to_live", "heard_text": "back to live" }).to_string()))
        .expect("request");
    let response = router(state).oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json body");
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// Say "back to live" to the playback-control skill; return the spoken
/// confirmation text.
async fn voice_back_to_live(state: Arc<ServerState>) -> String {
    let ctx = OrchestratorContext::new(state);
    let skill = PlaybackControlSkill::new();
    let utt = Utterance::text("back to live");
    let claim = skill.claim(&ctx, &utt).await.expect("skill claims back to live");
    let outcome = skill.dispatch(&ctx, &utt, claim).await.expect("outcome");
    outcome.confirmation.expect("spoken confirmation").text
}

async fn paths_requested(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .expect("request recording")
        .iter()
        .map(|r| r.url.path().to_string())
        .collect()
}

// spec: playback/back-to-live-on-on-demand-bbc-content-returns-not-applicable
#[tokio::test]
async fn back_to_live_on_on_demand_bbc_returns_not_applicable_without_seeking() {
    let _guard = env_guard();
    let resolver = resolver_reporting("state/playing-on-demand").await;
    let state = ServerState::new(config(resolver.uri(), "http://127.0.0.1:9".into()))
        .expect("state");
    state.playback.switch_provider(Provider::Bbc).await;

    let body = mcp_back_to_live(state.clone()).await;
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert_eq!(body["result"]["action"], json!("back_to_live"), "{body}");
    assert_eq!(body["result"]["status"], json!("not_applicable"), "{body}");
    assert_eq!(body["result"]["provider"], json!("bbc"), "{body}");

    assert_eq!(voice_back_to_live(state).await, "nothing to catch up to");

    let paths = paths_requested(&resolver).await;
    assert!(paths.iter().all(|p| p == "/state"), "{paths:?}");
    assert!(!paths.iter().any(|p| p == "/seek"), "no /seek: {paths:?}");
}

// spec: playback/back-to-live-while-current-provider-is-spotify-returns-not-applicable
#[tokio::test]
async fn back_to_live_while_spotify_returns_not_applicable_without_any_call() {
    let _guard = env_guard();
    let resolver = MockServer::start().await;
    let spotify = MockServer::start().await;
    let state = ServerState::new(config(resolver.uri(), spotify.uri())).expect("state");
    state.playback.switch_provider(Provider::Spotify).await;

    let body = mcp_back_to_live(state.clone()).await;
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["result"]["action"], json!("back_to_live"), "{body}");
    assert_eq!(body["result"]["status"], json!("not_applicable"), "{body}");
    assert_eq!(body["result"]["provider"], json!("spotify"), "{body}");

    assert_eq!(voice_back_to_live(state).await, "nothing to catch up to");

    assert_eq!(paths_requested(&resolver).await, Vec::<String>::new());
    assert_eq!(paths_requested(&spotify).await, Vec::<String>::new());
}

// spec: playback/back-to-live-with-nothing-playing
#[tokio::test]
async fn back_to_live_with_nothing_playing_returns_nothing_playing() {
    let _guard = env_guard();
    for case in ["state/idle", "state/stopped"] {
        let resolver = resolver_reporting(case).await;
        let state = ServerState::new(config(resolver.uri(), "http://127.0.0.1:9".into()))
            .expect("state");
        state.playback.switch_provider(Provider::Bbc).await;

        let body = mcp_back_to_live(state.clone()).await;
        assert_eq!(body["ok"], json!(true), "{case}: {body}");
        assert_eq!(body["result"]["action"], json!("back_to_live"), "{case}: {body}");
        assert_eq!(body["result"]["status"], json!("nothing_playing"), "{case}: {body}");

        assert_eq!(voice_back_to_live(state).await, "nothing's playing", "{case}");
    }
}

// spec: playback/back-to-live-when-resolver-is-unreachable
#[tokio::test]
async fn back_to_live_when_resolver_unreachable_returns_resolver_unavailable() {
    let _guard = env_guard();
    // Port 9 (discard) refuses the connection: a network error on GET /state.
    let state = ServerState::new(config(
        "http://127.0.0.1:9".into(),
        "http://127.0.0.1:9".into(),
    ))
    .expect("state");
    state.playback.switch_provider(Provider::Bbc).await;

    let body = mcp_back_to_live(state.clone()).await;
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["result"]["action"], json!("back_to_live"), "{body}");
    assert_eq!(body["result"]["status"], json!("resolver_unavailable"), "{body}");

    assert_eq!(
        voice_back_to_live(state).await,
        "Sorry, I can't reach the player right now."
    );
}
