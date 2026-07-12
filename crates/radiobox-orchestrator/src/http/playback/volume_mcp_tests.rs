//! MCP-adapter tests for `dispatch_volume_mcp`. Guard the JSON envelope
//! shapes and `AppError::PlaybackFailed.message` prefix strings.
//! Provider-routing logic is covered in `crate::playback_ops::volume::tests`
//! — these tests only assert the adapter's wrapping.
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::errors::AppError;
use super::tests_common::{bbc_state_with_resolver, spotify_state_with_resolver};
use super::{dispatch_volume_mcp, execute_playback_control_with_delta};
use radiobox_common::tool_schemas::PlaybackControlRequestAction;

/// BBC provider: envelope shape has `provider: "bbc"` and correct fields.
#[tokio::test]
async fn bbc_volume_up_envelope_shape() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 55,
            "clamped": false,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_volume_mcp(&state, "volume_up", 10)
        .await
        .expect("BBC volume up should succeed");

    assert_eq!(value["action"], "volume_up");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["volume_percent"], 55u64);
    assert_eq!(value["clamped"], false);
}

/// Spotify provider: `current_provider=Spotify` → envelope labels `provider: "spotify"`.
/// No Spotify Web API call is made; volume goes through resolver (§D9).
#[tokio::test]
async fn spotify_volume_up_envelope_shape() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let resolver = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 70,
            "clamped": false,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = spotify_state_with_resolver(&dir, &accounts, resolver.uri()).await;
    let value = dispatch_volume_mcp(&state, "volume_up", 10)
        .await
        .expect("Spotify volume up should succeed");

    assert_eq!(value["action"], "volume_up");
    assert_eq!(value["provider"], "spotify");
    assert_eq!(value["volume_percent"], 70u64);
    assert_eq!(value["clamped"], false);
}

/// VolumeUp/VolumeDown step size must match the per-user-level step of the
/// calibrated absolute scale (8 amixer-% per level). Verified via the public
/// `execute_playback_control_with_delta` path so the literal in the dispatch
/// switch is what's actually exercised.
#[tokio::test]
async fn volume_up_and_down_post_delta_eight_percent() {
    for (action, expected_delta, returned_percent) in [
        (PlaybackControlRequestAction::VolumeUp, 8i32, 68u64),
        (PlaybackControlRequestAction::VolumeDown, -8i32, 52u64),
    ] {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(wiremock::matchers::body_json(
                json!({ "delta_percent": expected_delta }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": returned_percent,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = execute_playback_control_with_delta(&state, action, None, None)
            .await
            .unwrap_or_else(|e| panic!("{action:?} should succeed, got: {e:?}"));

        let expected_action = if expected_delta > 0 {
            "volume_up"
        } else {
            "volume_down"
        };
        assert_eq!(value["action"], expected_action);
        assert_eq!(value["volume_percent"], returned_percent);
    }
}

/// Resolver 5xx → `AppError::PlaybackFailed` with `resolver_volume_failed:` prefix.
#[tokio::test]
async fn resolver_5xx_maps_to_playback_failed_with_prefix() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let err = dispatch_volume_mcp(&state, "volume_up", 10)
        .await
        .expect_err("5xx should produce PlaybackFailed");

    match err {
        AppError::PlaybackFailed { tool, message } => {
            assert_eq!(tool.as_deref(), Some("playback_control"));
            assert!(
                message.starts_with("resolver_volume_failed: "),
                "message must have resolver_volume_failed: prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}
