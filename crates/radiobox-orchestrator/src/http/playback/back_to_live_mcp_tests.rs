//! MCP-adapter tests for `dispatch_back_to_live_mcp`. Guard the JSON
//! envelope shapes and `AppError::PlaybackFailed.message` prefix strings.
//! Provider-routing logic is covered in `crate::playback_ops::back_to_live::tests`
//! — these tests only assert the adapter's wrapping.
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::errors::AppError;
use super::dispatch_back_to_live_mcp;
use super::tests_common::{bbc_state_with_resolver, spotify_state};

/// Spotify provider → not_applicable envelope.
#[tokio::test]
async fn spotify_returns_not_applicable_envelope() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let state = spotify_state(&dir, &accounts, &api).await;

    let value = dispatch_back_to_live_mcp(&state)
        .await
        .expect("Spotify refusal is Ok");

    assert_eq!(value["action"], "back_to_live");
    assert_eq!(value["status"], "not_applicable");
    assert_eq!(value["provider"], "spotify");
}

/// BBC + resolver unreachable → resolver_unavailable envelope.
#[tokio::test]
async fn resolver_unreachable_returns_resolver_unavailable_envelope() {
    // Port 1: privileged/closed → connection refused immediately.
    let state = bbc_state_with_resolver("http://127.0.0.1:1".to_string());

    let value = dispatch_back_to_live_mcp(&state)
        .await
        .expect("unreachable resolver is Ok(resolver_unavailable)");

    assert_eq!(value["action"], "back_to_live");
    assert_eq!(value["status"], "resolver_unavailable");
}

/// BBC + resolver idle → nothing_playing envelope.
#[tokio::test]
async fn bbc_idle_returns_nothing_playing_envelope() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_back_to_live_mcp(&state)
        .await
        .expect("idle is Ok(nothing_playing)");

    assert_eq!(value["action"], "back_to_live");
    assert_eq!(value["status"], "nothing_playing");
}

/// BBC + on-demand (no stationId) → not_applicable/on_demand envelope.
#[tokio::test]
async fn bbc_on_demand_returns_not_applicable_on_demand_envelope() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "title": "Desert Island Discs",
        })))
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_back_to_live_mcp(&state)
        .await
        .expect("on-demand is Ok(not_applicable)");

    assert_eq!(value["action"], "back_to_live");
    assert_eq!(value["status"], "not_applicable");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "on_demand");
}

/// BBC live + seek ok → success envelope with provider/kind/swapped.
#[tokio::test]
async fn bbc_live_seek_ok_returns_success_envelope() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "mode": "live_edge",
            "swapped": true,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_back_to_live_mcp(&state)
        .await
        .expect("live seek should succeed");

    assert_eq!(value["action"], "back_to_live");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "live");
    assert_eq!(value["swapped"], true);
    // No status field on success.
    assert!(value.get("status").is_none());
}

/// BBC live + seek 5xx → `AppError::PlaybackFailed` with `resolver_seek_failed:` prefix.
#[tokio::test]
async fn bbc_live_seek_5xx_returns_resolver_seek_failed_prefix() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let err = dispatch_back_to_live_mcp(&state)
        .await
        .expect_err("5xx seek must produce PlaybackFailed");

    match err {
        AppError::PlaybackFailed { tool, message } => {
            assert_eq!(tool.as_deref(), Some("playback_control"));
            assert!(
                message.starts_with("resolver_seek_failed: "),
                "message must have resolver_seek_failed: prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}

/// MCP path never fires TTS. Since tts_enabled=false in test_config,
/// tts_client is None, and dispatch_confirmation returns None immediately.
/// We assert via bbc_state() (no tts server) — the test simply completing
/// without panic proves no TTS HTTP call was attempted.
#[tokio::test]
async fn mcp_back_to_live_never_fires_tts() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "mode": "live_edge",
            "swapped": false,
        })))
        .mount(&resolver)
        .await;

    // tts_url points at a closed port. If any TTS call were made it would
    // fail at the network layer; tts_enabled=false means no call is made.
    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_back_to_live_mcp(&state)
        .await
        .expect("MCP live seek should succeed without TTS");

    assert_eq!(value["action"], "back_to_live");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "live");
    assert_eq!(value["swapped"], false);
    // No tts field in MCP response — MCP path never sets it.
    assert!(
        value.get("tts").is_none(),
        "MCP response must not have tts field"
    );
}
