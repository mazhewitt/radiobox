//! Unit tests for the show fallback of a refused episode play
//! (`.scratch/spotify-track-play-refused-silent/02`): a `uris` episode play
//! answered 403 "Restriction violated" is retried once, at once, as the
//! episode's show with the episode as the starting point.

use std::time::{Duration, Instant};

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::{ContextKind, SpotifyError};
use super::track_fallback_tests::{client_with_transfer, device, play_requests, RESTRICTED};

const EPISODE: &str = "spotify:episode:HARDFORKLATEST";
const SHOW: &str = "spotify:show:HARDFORK";

async fn mount_episode_play(api: &MockServer, status: u16, body: &str) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .and(body_json(json!({ "uris": [EPISODE] })))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_string()))
        .expect(1)
        .mount(api)
        .await;
}

async fn mount_show_retry(api: &MockServer, status: u16, body: &str, expect: u64) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .and(body_json(
            json!({ "context_uri": SHOW, "offset": { "uri": EPISODE } }),
        ))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_string()))
        .expect(expect)
        .mount(api)
        .await;
}

// spec-pending (link on archive of openspec/changes/spotify-episode-play-retry-as-show): spotify-playback/a-refused-episode-play-is-retried-as-its-show-and-plays
#[tokio::test]
async fn refused_episode_play_is_retried_at_once_as_show_with_episode_offset() {
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_secs(5)).await;
    mount_episode_play(&api, 403, RESTRICTED).await;
    mount_show_retry(&api, 204, "", 1).await;

    let started = Instant::now();
    client
        .play_with_context_fallback(EPISODE, &ContextKind::Episode, &device(), Some(SHOW))
        .await
        .expect("the show retry was accepted");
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
        Some("kitchen-id")
    );
}

// spec-pending (link on archive of openspec/changes/spotify-episode-play-retry-as-show): spotify-playback/a-refused-episode-play-whose-retry-is-also-refused-is-a-failure
#[tokio::test]
async fn refused_episode_play_whose_show_retry_is_refused_and_never_starts_is_rejected() {
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_millis(200)).await;
    mount_episode_play(&api, 403, RESTRICTED).await;
    mount_show_retry(&api, 403, RESTRICTED, 1).await;

    let err = client
        .play_with_context_fallback(EPISODE, &ContextKind::Episode, &device(), Some(SHOW))
        .await
        .expect_err("both refused and nothing started");
    assert!(
        matches!(err, SpotifyError::Rejected { status: 403, .. }),
        "one rejected-play error, got {err:?}"
    );
    assert_eq!(play_requests(&api).await, 2, "exactly one retry");
    assert_eq!(*client.played_device_id.lock().unwrap(), None);
}

// spec-pending (link on archive of openspec/changes/spotify-episode-play-retry-as-show): spotify-playback/a-refused-episode-play-with-no-known-show-is-not-retried
#[tokio::test]
async fn refused_episode_play_without_show_is_not_retried() {
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_millis(200)).await;
    mount_episode_play(&api, 403, RESTRICTED).await;

    let err = client
        .play_with_context_fallback(EPISODE, &ContextKind::Episode, &device(), None)
        .await
        .expect_err("no show, no retry, nothing started");
    assert!(
        matches!(err, SpotifyError::Rejected { status: 403, .. }),
        "got {err:?}"
    );
    assert_eq!(play_requests(&api).await, 1);
}

#[tokio::test]
async fn episode_play_refused_other_than_restriction_is_not_retried() {
    let dir = TempDir::new().unwrap();
    let (client, _accounts, api) = client_with_transfer(&dir, Duration::from_millis(200)).await;
    mount_episode_play(
        &api,
        403,
        r#"{"error":{"status":403,"message":"Premium required"}}"#,
    )
    .await;
    mount_show_retry(&api, 204, "", 0).await;

    let err = client
        .play_with_context_fallback(EPISODE, &ContextKind::Episode, &device(), Some(SHOW))
        .await
        .expect_err("a non-restriction 403 stays a failure");
    assert!(
        matches!(err, SpotifyError::Rejected { status: 403, .. }),
        "got {err:?}"
    );
    assert_eq!(play_requests(&api).await, 1);
}
