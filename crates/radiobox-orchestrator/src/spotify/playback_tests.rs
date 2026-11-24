//! Unit tests for `playback.rs` (wiremock Spotify).

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::tests_common::{
    build_client, setup_with_device, standard_search_setup, write_token,
};
use super::super::{ContextKind, DeviceInfo, NowPlaying, SpotifyClient, SpotifyError};

#[tokio::test]
async fn currently_playing_uri_requests_episode_additional_types_and_returns_uri() {
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    // The `additional_types=episode` query param is load-bearing: without
    // it Spotify returns only track items, so podcast episodes never
    // surface and the relative-ordinal path always misses. Pin it.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .and(query_param("additional_types", "episode"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "item": {"uri": "spotify:episode:E4", "name": "Ep 4"}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let uri = client
        .currently_playing_uri()
        .await
        .expect("should succeed");
    assert_eq!(uri.as_deref(), Some("spotify:episode:E4"));
}

#[tokio::test]
async fn currently_playing_uri_204_is_none() {
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let uri = client
        .currently_playing_uri()
        .await
        .expect("should succeed");
    assert!(uri.is_none());
}

#[tokio::test]
async fn play_context_transfers_when_device_inactive_then_plays() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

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
        .expect(1)
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: false,
    };
    client
        .play_context("spotify:album:ALB1", &ContextKind::Album, &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_always_transfers() {
    // Even when is_active == true, the client MUST issue the transfer call
    // (PUT /v1/me/player with play: false) before the play call.
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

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
        .and(body_json(
            json!({ "device_ids": ["kitchen-id"], "play": false }),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: true,
    };
    client
        .play_context("spotify:playlist:PL1", &ContextKind::Playlist, &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_routes_to_radiobox_when_phone_is_focused() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devices": [
                {"id": "phone-id", "name": "iPhone", "is_active": true, "type": "Smartphone"},
                {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"},
            ]
        })))
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .and(body_json(
            json!({ "device_ids": ["kitchen-id"], "play": false }),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = client
        .lookup_device_by_name("Radiobox")
        .await
        .expect("lookup ok")
        .expect("Radiobox present");
    assert_eq!(device.id, "kitchen-id");
    assert!(
        !device.is_active,
        "Radiobox should be reported inactive — the phone is focused"
    );
    client
        .play_context("spotify:album:ALB2", &ContextKind::Album, &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_track_uses_uris_body() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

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
        .expect(1)
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_json(json!({"uris": ["spotify:track:RUTH"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: true,
    };
    client
        .play_context("spotify:track:RUTH", &ContextKind::Track, &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_album_uses_context_uri_body() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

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
        .expect(1)
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_json(json!({"context_uri": "spotify:album:ABC"})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: true,
    };
    client
        .play_context("spotify:album:ABC", &ContextKind::Album, &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_show_uses_context_uri_body() {
    // add-spotify-podcasts spec scenario "Show context URI plays
    // without an episode lookup": Show MUST dispatch via
    // `context_uri`, NOT `uris=[...]`. Spotify Connect handles
    // episode selection server-side; the orchestrator never fetches
    // `/v1/shows/{id}/episodes`.
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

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
        .expect(1)
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_json(
            json!({"context_uri": "spotify:show:5L9aXxRO2X3iSJjvgFhEsa"}),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: true,
    };
    client
        .play_context(
            "spotify:show:5L9aXxRO2X3iSJjvgFhEsa",
            &ContextKind::Show,
            &device,
        )
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_episode_uses_uris_body() {
    // add-spotify-podcast-latest task 1.3: Episode dispatches via
    // `uris=[...]`, not `context_uri`. Spotify requires this shape
    // for single-episode playback; `context_uri` with an episode URI
    // results in HTTP 400.
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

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
        .expect(1)
        .mount(&api)
        .await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_json(json!({"uris": ["spotify:episode:EP1"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: true,
    };
    client
        .play_context("spotify:episode:EP1", &ContextKind::Episode, &device)
        .await
        .expect("play_context");
}

/// Spotify answers the play step with 403 "Restriction violated"; the
/// transfer before it is accepted. Returns the client and the two mock
/// servers (kept alive by the caller).
async fn client_whose_play_is_restricted(
    dir: &TempDir,
    confirm: std::time::Duration,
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
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            r#"{"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#,
        ))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri())
        .await
        .with_play_confirm_timeout(confirm);
    (client, accounts, api)
}

// spec: spotify-playback/a-refused-play-that-starts-anyway-is-a-success
#[tokio::test]
async fn play_context_403_restriction_on_play_succeeds_once_librespot_reports_playing() {
    // Field-observed (Pi, 2026-06-13, 2026-09-20): a play issued right
    // after a reclaim restarted librespot returns 403 "Restriction
    // violated" but playback still starts. librespot's `playing` event is
    // what makes it a success.
    let dir = TempDir::new().unwrap();
    let (client, _accounts, _api) =
        client_whose_play_is_restricted(&dir, std::time::Duration::from_secs(5)).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: false,
    };
    let librespot_starts = async {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        client
            .activity
            .note_event("playing", std::time::Instant::now());
    };
    let (played, ()) = tokio::join!(
        client.play_context("spotify:album:ALB1", &ContextKind::Album, &device),
        librespot_starts
    );
    played.expect("a 403 Restriction violated followed by `playing` is a success");
    assert_eq!(
        client.played_device_id.lock().unwrap().as_deref(),
        Some("kitchen-id"),
        "a confirmed play is remembered for the wake-word pause"
    );
}

// spec: spotify-playback/a-refused-play-that-never-starts-is-a-failure
#[tokio::test]
async fn play_context_403_restriction_on_play_without_playing_is_a_failure() {
    // Field-observed (Pi, 2026-11-23): two single-track plays returned 403
    // "Restriction violated", librespot loaded nothing, and the turn was
    // reported as a success in a silent kitchen. A `playing` from BEFORE
    // this play (the previous session) must not confirm it.
    let dir = TempDir::new().unwrap();
    let (client, _accounts, _api) =
        client_whose_play_is_restricted(&dir, std::time::Duration::from_millis(200)).await;
    client
        .activity
        .note_event("playing", std::time::Instant::now());
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: false,
    };
    let err = client
        .play_context("spotify:track:GAM", &ContextKind::Track, &device)
        .await
        .expect_err("a 403 with no `playing` afterwards must not be a success");
    assert!(
        matches!(err, SpotifyError::Rejected { status: 403, .. }),
        "got {err:?}"
    );
    assert_eq!(
        *client.played_device_id.lock().unwrap(),
        None,
        "a play that never started is not remembered"
    );
}

#[tokio::test]
async fn play_context_403_restriction_violated_on_transfer_proceeds_to_play() {
    // A 403 Restriction violated on the transfer must not abort — the play
    // call still runs (and here succeeds).
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");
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
        .respond_with(ResponseTemplate::new(403).set_body_string(
            r#"{"error":{"status":403,"message":"Player command failed: Restriction violated"}}"#,
        ))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: false,
    };
    client
        .play_context("spotify:playlist:PL1", &ContextKind::Playlist, &device)
        .await
        .expect("403 Restriction violated on transfer must proceed to play");
}

#[tokio::test]
async fn play_context_non_restriction_403_still_errors() {
    // Regression guard: only "Restriction violated" 403s are benign. Any
    // other 403 (e.g. a scope/permission failure) must still surface.
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");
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
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(
            ResponseTemplate::new(403).set_body_string(
                r#"{"error":{"status":403,"message":"Insufficient client scope"}}"#,
            ),
        )
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = DeviceInfo {
        id: "kitchen-id".to_string(),
        is_active: true,
    };
    let err = client
        .play_context("spotify:album:ABC", &ContextKind::Album, &device)
        .await
        .expect_err("a non-restriction 403 must still error");
    assert!(matches!(err, SpotifyError::Rejected { status: 403, .. }));
}

#[tokio::test]
async fn pause_calls_pause_endpoint() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;

    // Body-less PUTs MUST carry Content-Length: 0 — Spotify's API
    // gateway rejects without it.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .and(header("content-length", "0"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.pause().await.expect("pause");
}

#[tokio::test]
async fn pause_404_maps_to_device_not_found() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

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
        .and(path("/v1/me/player/pause"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_string(r#"{"error":{"status":404,"message":"Device not found"}}"#),
        )
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let err = client.pause().await.expect_err("should fail");
    assert!(matches!(err, SpotifyError::DeviceNotFound { .. }));
}

#[tokio::test]
async fn currently_playing_204_is_idle() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let np = client.currently_playing().await.expect("ok");
    assert_eq!(np, NowPlaying::Idle);
}

#[tokio::test]
async fn currently_playing_maps_track_to_playing() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "progress_ms": 42000,
            "item": {
                "name": "Track Name",
                "duration_ms": 180000,
                "artists": [{"name": "The Weeknd"}]
            }
        })))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let np = client.currently_playing().await.expect("ok");
    match np {
        NowPlaying::Playing {
            title,
            artist,
            position_ms,
            duration_ms,
        } => {
            assert_eq!(title, "Track Name");
            assert_eq!(artist.as_deref(), Some("The Weeknd"));
            assert_eq!(position_ms, 42000);
            assert_eq!(duration_ms, Some(180000));
        }
        other => panic!("expected Playing, got {:?}", other),
    }
}

#[tokio::test]
async fn next_posts_to_next_endpoint_with_device_id() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

    Mock::given(method("POST"))
        .and(path("/v1/me/player/next"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.next().await.expect("next");
}

#[tokio::test]
async fn next_404_maps_to_no_active_session() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

    Mock::given(method("POST"))
        .and(path("/v1/me/player/next"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let err = client.next().await.expect_err("should fail");
    assert!(matches!(err, SpotifyError::NoActiveSession));
}

// spec: spotify-playback/previous-succeeds-against-a-live-spotify-session
#[tokio::test]
async fn previous_posts_to_previous_endpoint_with_device_id() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

    Mock::given(method("POST"))
        .and(path("/v1/me/player/previous"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.previous().await.expect("previous");
}

#[tokio::test]
async fn previous_404_maps_to_no_active_session() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

    Mock::given(method("POST"))
        .and(path("/v1/me/player/previous"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let err = client.previous().await.expect_err("should fail");
    assert!(matches!(err, SpotifyError::NoActiveSession));
}

#[tokio::test]
async fn restart_track_puts_seek_to_position_zero() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .and(query_param("position_ms", "0"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.restart_track().await.expect("restart_track");
}

#[tokio::test]
async fn restart_track_404_maps_to_no_active_session() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let err = client.restart_track().await.expect_err("should fail");
    assert!(matches!(err, SpotifyError::NoActiveSession));
}
