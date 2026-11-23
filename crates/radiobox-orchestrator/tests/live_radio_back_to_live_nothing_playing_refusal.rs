//! live-radio: "back to live" while the resolver is idle is a graceful
//! refusal. The MCP `playback_control` tool (through the production router)
//! gives the envelope, the voice `PlaybackControlSkill` gives the spoken
//! text, and the wiremock resolver records every request so the test can
//! show nothing but the state read reached it (no seek, swap or respawn).

mod http_common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_common::*;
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

async fn idle_resolver() -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    resolver
}

async fn state_for(resolver: &MockServer) -> Arc<ServerState> {
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.uri();
    cfg.subsystems.spotify_api_base = "http://127.0.0.1:9".into();
    let state = ServerState::new(cfg).expect("state");
    state.playback.switch_provider(Provider::Bbc).await;
    state
}

async fn requests_made(resolver: &MockServer) -> Vec<(String, String)> {
    resolver
        .received_requests()
        .await
        .expect("request recording")
        .iter()
        .map(|r| (r.method.to_string(), r.url.path().to_string()))
        .collect()
}

fn only_state_reads(requests: &[(String, String)]) -> bool {
    requests.iter().all(|(m, p)| m == "GET" && p == "/state")
}

// spec: live-radio/back-to-live-with-nothing-playing-returns-refusal
#[tokio::test]
async fn back_to_live_while_resolver_idle_refuses_without_touching_playback() {
    let _guard = env_guard();

    // MCP adapter: the refusal envelope.
    let resolver = idle_resolver().await;
    let state = state_for(&resolver).await;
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
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["result"]["action"], json!("back_to_live"), "{body}");
    assert_eq!(body["result"]["status"], json!("nothing_playing"), "{body}");
    let requests = requests_made(&resolver).await;
    assert!(!requests.is_empty(), "the precheck reads resolver state");
    assert!(only_state_reads(&requests), "no seek/swap/respawn: {requests:?}");

    // Voice adapter: the spoken refusal.
    let resolver = idle_resolver().await;
    let state = state_for(&resolver).await;
    let ctx = OrchestratorContext::new(state);
    let skill = PlaybackControlSkill::new();
    let utt = Utterance::text("back to live");
    let claim = skill.claim(&ctx, &utt).await.expect("skill claims back to live");
    let outcome = skill.dispatch(&ctx, &utt, claim).await.expect("outcome");
    assert_eq!(outcome.result["status"], json!("nothing_playing"));
    assert_eq!(outcome.confirmation.expect("spoken refusal").text, "nothing's playing");
    let requests = requests_made(&resolver).await;
    assert!(only_state_reads(&requests), "no seek/swap/respawn: {requests:?}");
}
