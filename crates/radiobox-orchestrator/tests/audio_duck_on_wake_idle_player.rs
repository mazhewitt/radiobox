//! `/listening/start` when nothing is playing (audio-duck-on-wake).
//!
//! The resolver's `/pause` on an idle or stopped player is a no-op that
//! answers with its current state; the orchestrator must report
//! `paused: false` so the satellite knows nothing was paused.

mod http_common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn listening_start_over_resolver_state(state_case: &str) -> Value {
    let resolver = MockServer::start().await;
    // `/pause` answers with the player state, the same shape as `/state`.
    Mock::given(method("POST"))
        .and(path("/pause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract(state_case)))
        .expect(1)
        .mount(&resolver)
        .await;

    let mut cfg = test_config();
    cfg.resolver_url = resolver.uri();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    assert!(!state.chime.is_active(), "no chime is firing");

    let request = Request::builder()
        .method("POST")
        .uri("/listening/start")
        .body(Body::empty())
        .expect("build request");
    let response = router(state)
        .oneshot(request)
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);

    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .expect("read body");
    let body: Value = serde_json::from_slice(&bytes).expect("parse json");
    resolver.verify().await;
    body
}

// spec: audio-duck-on-wake/wake-detection-when-nothing-is-playing-returns-paused-false
#[tokio::test]
async fn listening_start_when_resolver_idle_returns_paused_false() {
    let body = listening_start_over_resolver_state("state/idle").await;

    assert_eq!(body["result"]["paused"], false);
    assert_eq!(body["result"]["state"], "idle");
    assert!(body["result"]["listen_token"].as_u64().is_some());
}

// spec: audio-duck-on-wake/wake-detection-when-nothing-is-playing-returns-paused-false
#[tokio::test]
async fn listening_start_when_resolver_stopped_returns_paused_false() {
    let body = listening_start_over_resolver_state("state/stopped").await;

    assert_eq!(body["result"]["paused"], false);
    assert_eq!(body["result"]["state"], "stopped");
    assert!(body["result"]["listen_token"].as_u64().is_some());
}
