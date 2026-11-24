//! playback: a restarted orchestrator (a freshly built `ServerState`, no
//! provider seeded, nothing played this session) starts on the BBC. The
//! first stop/pause go to the resolver (a no-op while it is idle) and a bare
//! resume fails with `playback_failed` without calling any backend.
//! Wiremock stand-ins record every resolver and Spotify Web API request.

mod http_common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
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

async fn mcp(state: Arc<ServerState>, action: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/mcp/tools/playback_control")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "action": action, "heard_text": action }).to_string()))
        .expect("request");
    let response = router(state).oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&bytes).expect("json body"))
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

// spec: playback/container-restart-returns-to-bbc-default
#[tokio::test]
async fn after_restart_provider_is_bbc_stop_pause_hit_the_resolver_and_bare_resume_fails() {
    let _guard = env_guard();
    // An idle resolver: stop and pause are no-ops that report idle.
    let resolver = MockServer::start().await;
    for route in ["/stop", "/pause"] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
            .mount(&resolver)
            .await;
    }
    let spotify = MockServer::start().await;

    // WHEN the orchestrator starts afresh.
    let state = ServerState::new(config(resolver.uri(), spotify.uri())).expect("state");

    // THEN current_provider initialises to Bbc.
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);

    // AND the first stop and pause route to the resolver, a no-op while idle.
    let (status, body) = mcp(state.clone(), "stop").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["result"]["state"], contract("state/idle")["state"], "{body}");
    let (status, body) = mcp(state.clone(), "pause").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["result"]["state"], contract("state/idle")["state"], "{body}");
    assert_eq!(paths_requested(&resolver).await, vec!["/stop", "/pause"]);

    // AND a bare resume calls no backend and fails with playback_failed.
    let (status, body) = mcp(state.clone(), "resume").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["ok"], json!(false), "{body}");
    assert_eq!(body["error"]["kind"], json!("playback_failed"), "{body}");
    assert_eq!(body["error"]["message"], json!("no previous playback to resume"), "{body}");
    assert_eq!(paths_requested(&resolver).await, vec!["/stop", "/pause"], "resume calls no resolver");
    assert!(paths_requested(&spotify).await.is_empty(), "no Spotify Web API call");
}
