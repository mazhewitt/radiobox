//! Unit tests for the album fallback of a refused track play
//! (`.scratch/spotify-track-play-refused-silent/01`): a `uris` play answered
//! 403 "Restriction violated" is retried once, at once, as the track's album
//! with the track as the starting point.

use std::time::{Duration, Instant};

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::tests_common::{build_client, write_token};
use super::super::{ContextKind, DeviceInfo, SpotifyClient, SpotifyError};

const TRACK: &str = "spotify:track:3jJm28Q9MEhnRbxk2LdfkK";
const ALBUM: &str = "spotify:album:BLACKSEA";
pub(super) const RESTRICTED: &str = r#"{"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#;

pub(super) fn device() -> DeviceInfo {
    DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: false,
    }
}

/// A client whose transfer is accepted; play mocks are mounted by the test.
pub(super) async fn client_with_transfer(
    dir: &TempDir,
    confirm: Duration,
) -> (SpotifyClient, MockServer, MockServer) {
    let token_path = write_token(dir, "RT");
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri())
        .await
        .with_play_confirm_timeout(confirm);
    (client, accounts, api)
}

async fn mount_uris_play(api: &MockServer, status: u16, body: &str) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .and(body_json(json!({ "uris": [TRACK] })))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_string()))
        .expect(1)
        .mount(api)
        .await;
}

async fn mount_album_retry(api: &MockServer, status: u16, body: &str, expect: u64) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .and(body_json(
            json!({ "context_uri": ALBUM, "offset": { "uri": TRACK } }),
        ))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_string()))
        .expect(expect)
        .mount(api)
        .await;
}

pub(super) async fn play_requests(api: &MockServer) -> usize {
    api.received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/v1/me/player/play")
        .count()
}

// spec: spotify-playback/a-refused-track-play-is-retried-as-its-album-and-plays
#[tokio::test]
async fn refused_track_play_is_retried_at_once_as_album_with_track_offset() {
    // A long confirmation window: if the retry waited for it, the elapsed
    // time would be ~5 s, not well under one.
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_secs(5)).await;
    mount_uris_play(&api, 403, RESTRICTED).await;
    mount_album_retry(&api, 204, "", 1).await;

    let started = Instant::now();
    client
        .play_with_context_fallback(TRACK, &ContextKind::Track, &device(), Some(ALBUM))
        .await
        .expect("the album retry was accepted");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(1),
        "the retry must not wait the confirmation window first; took {elapsed:?}"
    );
    assert_eq!(
        play_requests(&api).await,
        2,
        "the refused play plus one retry"
    );
    assert_eq!(
        client.played_device_id.lock().unwrap().as_deref(),
        Some("kitchen-id"),
        "the fallback play is remembered for the wake-word pause"
    );
}

// spec: spotify-playback/a-refused-track-play-whose-retry-is-also-refused-is-a-failure
#[tokio::test]
async fn refused_track_play_whose_album_retry_is_refused_and_never_starts_is_rejected() {
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_millis(200)).await;
    mount_uris_play(&api, 403, RESTRICTED).await;
    mount_album_retry(&api, 403, RESTRICTED, 1).await;

    let err = client
        .play_with_context_fallback(TRACK, &ContextKind::Track, &device(), Some(ALBUM))
        .await
        .expect_err("both refused and nothing started");
    assert!(
        matches!(err, SpotifyError::Rejected { status: 403, .. }),
        "got {err:?}"
    );
    assert_eq!(play_requests(&api).await, 2, "exactly one retry");
    assert_eq!(*client.played_device_id.lock().unwrap(), None);
}

#[tokio::test]
async fn refused_album_retry_that_librespot_reports_playing_is_a_success() {
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_secs(5)).await;
    mount_uris_play(&api, 403, RESTRICTED).await;
    mount_album_retry(&api, 403, RESTRICTED, 1).await;

    let librespot_starts = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        client.activity.note_event("playing", Instant::now());
    };
    let device = device();
    let (played, ()) = tokio::join!(
        client.play_with_context_fallback(TRACK, &ContextKind::Track, &device, Some(ALBUM)),
        librespot_starts
    );
    played.expect("a refused retry followed by `playing` is a success");
    assert_eq!(play_requests(&api).await, 2);
    assert_eq!(
        client.played_device_id.lock().unwrap().as_deref(),
        Some("kitchen-id")
    );
}

#[tokio::test]
async fn refused_track_play_without_album_is_not_retried() {
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_millis(200)).await;
    mount_uris_play(&api, 403, RESTRICTED).await;

    let err = client
        .play_with_context_fallback(TRACK, &ContextKind::Track, &device(), None)
        .await
        .expect_err("no album, no retry, nothing started");
    assert!(
        matches!(err, SpotifyError::Rejected { status: 403, .. }),
        "got {err:?}"
    );
    assert_eq!(play_requests(&api).await, 1);
}

#[tokio::test]
async fn refused_album_play_is_not_retried() {
    // Only track plays get the fallback, even if a caller passes an album.
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_millis(200)).await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(403).set_body_string(RESTRICTED))
        .mount(&api)
        .await;

    let err = client
        .play_with_context_fallback(ALBUM, &ContextKind::Album, &device(), Some(ALBUM))
        .await
        .expect_err("album play refused and nothing started");
    assert!(
        matches!(err, SpotifyError::Rejected { status: 403, .. }),
        "got {err:?}"
    );
    assert_eq!(play_requests(&api).await, 1);
}

#[tokio::test]
async fn track_play_failing_other_than_restriction_is_not_retried() {
    // 500 and 401 (401 is first refreshed and re-sent by `api_request`, so
    // the `uris` play may go out twice; what matters is that no album retry
    // follows).
    for status in [500u16, 401] {
        let dir = TempDir::new().unwrap();
        let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_millis(200)).await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(body_json(json!({ "uris": [TRACK] })))
            .respond_with(ResponseTemplate::new(status).set_body_string("nope"))
            .mount(&api)
            .await;
        mount_album_retry(&api, 204, "", 0).await;

        let err = client
            .play_with_context_fallback(TRACK, &ContextKind::Track, &device(), Some(ALBUM))
            .await
            .expect_err("a non-restriction failure stays a failure");
        if status == 500 {
            assert!(
                matches!(err, SpotifyError::PlayFailed { status: 500, .. }),
                "got {err:?}"
            );
        }
        let album_retries = api
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("offset"))
            .count();
        assert_eq!(album_retries, 0, "HTTP {status}: no album retry");
    }
}
