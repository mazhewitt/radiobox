//! playback: "previous" while BBC live radio plays is refused. The MCP
//! `playback_control` tool answers an `ok: true` refusal envelope with no
//! `confirmation` slot, the voice skill speaks the radio refusal, and neither
//! the resolver nor the Spotify Web API is called. Wiremock stand-ins record
//! every request.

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

async fn mcp_previous(state: std::sync::Arc<ServerState>) -> Value {
    let request = Request::builder()
        .method("POST")
        .uri("/mcp/tools/playback_control")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "action": "previous", "heard_text": "previous" }).to_string()))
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

async fn request_count(server: &MockServer) -> usize {
    server.received_requests().await.expect("request recording").len()
}

// spec: playback/previous-while-current-provider-is-bbc-returns-a-refusal-envelope-and-speaks
#[tokio::test]
async fn previous_while_bbc_live_plays_refuses_by_envelope_and_voice_for_previous_and_go_back() {
    let _guard = env_guard();
    // The resolver is playing BBC live radio.
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    let spotify = MockServer::start().await;
    let state = ServerState::new(config(resolver.uri(), spotify.uri())).expect("state");
    state.playback.switch_provider(Provider::Bbc).await;

    let body = mcp_previous(state.clone()).await;

    // THEN the envelope is exactly the refusal, with no confirmation field.
    assert_eq!(
        body,
        json!({
            "ok": true,
            "tool": "playback_control",
            "result": { "action": "previous", "status": "not_supported_for_provider", "provider": "bbc" },
            "error": null,
        }),
    );
    assert!(body.get("confirmation").is_none(), "{body}");

    // AND the voice "previous" / "go back" speaks the radio refusal.
    let ctx = OrchestratorContext::new(state.clone());
    let skill = PlaybackControlSkill::new();
    for phrase in ["previous", "go back"] {
        let utt = Utterance::text(phrase);
        let claim = skill.claim(&ctx, &utt).await.expect("skill claims the phrase");
        let outcome = skill.dispatch(&ctx, &utt, claim).await.expect("outcome");
        assert_eq!(outcome.result["action"], json!("previous"), "{phrase}");
        assert_eq!(outcome.result["status"], json!("not_supported_for_provider"), "{phrase}");
        assert_eq!(
            outcome.confirmation.expect("voice refusal speaks").text,
            "there's nothing to skip on the radio",
            "{phrase}"
        );
    }

    // AND neither the resolver nor the Spotify Web API was called, so BBC
    // playback is untouched: the resolver still reports playing.
    assert_eq!(request_count(&resolver).await, 0, "no resolver call");
    assert_eq!(request_count(&spotify).await, 0, "no Spotify Web API call");
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
    let still: Value = reqwest::get(format!("{}/state", resolver.uri()))
        .await
        .expect("state request")
        .json()
        .await
        .expect("state json");
    assert_eq!(still["state"], json!("playing"));
}
