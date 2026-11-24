//! playback: `volume_set` level 5 when the resolver `POST /volume/host`
//! answers HTTP 500. The MCP `playback_control` tool answers an `ok: false`
//! envelope of kind `playback_failed` with a `resolver_volume_failed:`
//! message and speaks nothing; the voice "set volume 5" fails with the same
//! message prefix and Piper speaks "Sorry, I couldn't adjust the volume.",
//! carried as the failure's TTS diagnostic.
//!
//! Resolver, Piper and the satellite are wiremock servers; the spoken text is
//! read back from the requests Piper received.

mod http_common;

use axum::body::Body;
use axum::http::Request;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, PlaybackControlSkill};
use radiobox_orchestrator::spotify::Provider;
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spoken_texts(piper: &MockServer) -> Vec<String> {
    piper
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/speak")
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .filter_map(|b| b["text"].as_str().map(str::to_string))
        .collect()
}

async fn volume_host_posts(resolver: &MockServer) -> usize {
    resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path() == "/volume/host")
        .count()
}

// spec: playback/resolver-volume-failure-surfaces-as-ok-false-with-spoken-error
#[tokio::test]
async fn volume_set_five_with_resolver_500_fails_ok_false_on_mcp_and_speaks_error_on_voice() {
    let _guard = env_guard();
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
        .mount(&resolver)
        .await;
    let piper = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 1000, "audio_out": "default",
            "voice": "en_GB-northern_english_male-medium", "chars": 10,
        })))
        .mount(&piper)
        .await;
    let satellite = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&satellite)
        .await;

    let mut cfg = config_with_tts_satellite(&piper.uri(), &satellite.uri());
    cfg.resolver_url = resolver.uri();
    let state = ServerState::new(cfg).expect("state");
    state.playback.switch_provider(Provider::Bbc).await;

    // WHEN an MCP client POSTs volume_set level 5.
    let request = Request::builder()
        .method("POST")
        .uri("/mcp/tools/playback_control")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "action": "volume_set", "level": 5, "heard_text": "set volume 5" }).to_string()))
        .expect("request");
    let response = router(state.clone()).oneshot(request).await.expect("response");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json body");

    assert_eq!(volume_host_posts(&resolver).await, 1, "MCP volume_set calls the resolver: {body}");
    // THEN the envelope is ok:false, kind playback_failed, prefixed message.
    assert_eq!(body["ok"], json!(false), "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert_eq!(body["error"]["kind"], json!("playback_failed"), "{body}");
    let message = body["error"]["message"].as_str().expect("error message");
    assert!(message.starts_with("resolver_volume_failed: "), "{body}");
    // AND the MCP path speaks nothing.
    assert!(spoken_texts(&piper).await.is_empty(), "MCP path must not speak");

    // WHEN the voice path says "set volume 5".
    let ctx = OrchestratorContext::new(state.clone());
    let skill = PlaybackControlSkill::new();
    let utt = Utterance::text("set volume 5");
    let claim = skill.claim(&ctx, &utt).await.expect("skill claims set volume 5");
    let failure = skill
        .dispatch(&ctx, &utt, claim)
        .await
        .expect_err("voice volume_set must fail on resolver 500");

    assert_eq!(volume_host_posts(&resolver).await, 2, "voice volume_set calls the resolver");
    // THEN the turn fails with a resolver_volume_failed: message.
    assert!(
        failure.message.starts_with("resolver_volume_failed:"),
        "{}",
        failure.message
    );
    // AND Piper speaks the error, carried as the TTS diagnostic.
    assert_eq!(
        spoken_texts(&piper).await,
        vec!["Sorry, I couldn't adjust the volume.".to_string()]
    );
    let diag = failure.existing_error_tts.expect("error TTS diagnostic carried");
    assert_eq!(diag["attempted"], json!(true), "{diag}");
    assert_eq!(diag["success"], json!(true), "{diag}");
}
