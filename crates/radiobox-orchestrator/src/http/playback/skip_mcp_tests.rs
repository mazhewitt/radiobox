//! MCP-adapter tests for `dispatch_skip_mcp`. These guard the JSON
//! envelope shapes and the `AppError::PlaybackFailed.message` prefix
//! strings that downstream MCP clients depend on. The provider-routing
//! logic itself is covered in `crate::playback_ops::skip::tests` — these
//! tests only assert the adapter's wrapping.
use tempfile::TempDir;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::errors::AppError;
use super::tests_common::{bbc_state, degraded_spotify_state, spotify_state};
use super::{dispatch_skip_mcp, PlaybackControlRequestAction};

#[tokio::test]
async fn bbc_next_envelope_shape() {
    let state = bbc_state();
    let value = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
        .await
        .expect("BBC skip refusal is Ok");
    assert_eq!(value["action"], "next");
    assert_eq!(value["status"], "not_supported_for_provider");
    assert_eq!(value["provider"], "bbc");
}

#[tokio::test]
async fn bbc_previous_envelope_shape() {
    let state = bbc_state();
    let value = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Previous, "previous")
        .await
        .expect("BBC skip refusal is Ok");
    assert_eq!(value["action"], "previous");
    assert_eq!(value["status"], "not_supported_for_provider");
    assert_eq!(value["provider"], "bbc");
}

// spec: playback/voice-skip-on-spotify-and-mcp-skip-on-spotify-produce-the-same-provider-call
// spec: playback/next-while-current-provider-is-spotify-hits-spotify-web-api
#[tokio::test]
async fn spotify_next_envelope_shape() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/me/player/next"))
        .and(query_param("device_id", "dev-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let state = spotify_state(&dir, &accounts, &api).await;
    let value = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
        .await
        .expect("Spotify success");
    assert_eq!(value["action"], "next");
    assert_eq!(value["provider"], "spotify");
    // No "status" field on success envelopes.
    assert!(value.get("status").is_none());
}

/// `PlaybackOpsError::SpotifyNoActiveSession` → `AppError::PlaybackFailed`
/// with the exact `spotify_no_active_session:` prefix.
#[tokio::test]
async fn spotify_no_active_session_preserves_prefix() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    // 404 → SpotifyError::NoActiveSession → PlaybackOpsError::SpotifyNoActiveSession.
    Mock::given(method("POST"))
        .and(path("/v1/me/player/next"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;

    let state = spotify_state(&dir, &accounts, &api).await;
    let err = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
        .await
        .expect_err("404 should produce PlaybackFailed");
    match err {
        AppError::PlaybackFailed { tool, message } => {
            assert_eq!(tool.as_deref(), Some("playback_control"));
            assert!(
                message.starts_with("spotify_no_active_session: "),
                "message must preserve prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}

/// Degraded Spotify (missing token) → `spotify_unauthorised:` prefix.
#[tokio::test]
async fn spotify_degraded_preserves_unauthorised_prefix() {
    let state = degraded_spotify_state();

    let err = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
        .await
        .expect_err("degraded Spotify must error");
    match err {
        AppError::PlaybackFailed { message, .. } => {
            assert!(
                message.starts_with("spotify_unauthorised: "),
                "message must preserve prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}

/// Spotify 5xx → `spotify_skip_failed:` prefix.
#[tokio::test]
async fn spotify_5xx_preserves_skip_failed_prefix() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/me/player/next"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
        .mount(&api)
        .await;

    let state = spotify_state(&dir, &accounts, &api).await;
    let err = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
        .await
        .expect_err("5xx must produce PlaybackFailed");
    match err {
        AppError::PlaybackFailed { message, .. } => {
            assert!(
                message.starts_with("spotify_skip_failed: "),
                "message must preserve prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}

/// MCP `previous` with Spotify current: hits `POST /v1/me/player/previous`
/// on the named device, the envelope carries the Spotify outcome, and the
/// envelope holds nothing to speak (no confirmation on success).
// spec: playback/previous-while-current-provider-is-spotify-hits-spotify-web-api
#[tokio::test]
async fn spotify_previous_hits_web_api_and_returns_silent_envelope() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/me/player/previous"))
        .and(query_param("device_id", "dev-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let state = spotify_state(&dir, &accounts, &api).await;
    let value = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Previous, "previous")
        .await
        .expect("Spotify success");
    assert_eq!(value["action"], "previous");
    assert_eq!(value["provider"], "spotify");
    assert!(value.get("status").is_none());
    let keys: Vec<&String> = value.as_object().expect("object envelope").keys().collect();
    assert_eq!(keys.len(), 2, "envelope must carry no confirmation text, got {value}");
    api.verify().await;
}
