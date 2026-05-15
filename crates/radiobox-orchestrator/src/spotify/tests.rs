//! Unit tests for the SpotifyClient. Token storage + ranking are
//! testable without an HTTP server; everything else uses wiremock to
//! stand in for accounts.spotify.com / api.spotify.com.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{header, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

fn write_token(dir: &TempDir, refresh_token: &str) -> PathBuf {
    let p = dir.path().join("spotify-token.json");
    let tok = PersistedToken {
        refresh_token: refresh_token.to_string(),
        client_id: "test_client_id".to_string(),
        obtained_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        scopes: "user-read-playback-state user-modify-playback-state user-read-currently-playing"
            .to_string(),
    };
    fs::write(&p, serde_json::to_string_pretty(&tok).unwrap()).unwrap();
    p
}

async fn build_client(token_path: &std::path::Path, accounts: &str, api: &str) -> SpotifyClient {
    SpotifyClient::from_token_file(token_path.to_path_buf())
        .with_endpoints(accounts.to_string(), api.to_string())
}

#[tokio::test]
async fn missing_token_file_is_degraded() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("does-not-exist.json");
    let client = SpotifyClient::from_token_file(missing);
    let reason = client.is_degraded().await.expect("should be degraded");
    assert!(reason.contains("does-not-exist"), "reason: {}", reason);
}

#[tokio::test]
async fn malformed_token_file_is_degraded() {
    let dir = TempDir::new().unwrap();
    let p = dir.path().join("spotify-token.json");
    fs::write(&p, "not json {").unwrap();
    let client = SpotifyClient::from_token_file(p);
    let reason = client.is_degraded().await.expect("should be degraded");
    assert!(reason.contains("parse"), "reason: {}", reason);
}

#[tokio::test]
async fn refresh_persists_rotated_refresh_token() {
    // Live test of D3 + the bootstrap smoke finding: Spotify rotates the
    // refresh_token, we must atomic-rewrite it or the next refresh dies.
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "OLD_RT");

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT1",
            "refresh_token": "ROTATED_RT",
            "expires_in": 3600,
            "scope": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
            "token_type": "Bearer",
        })))
        .mount(&accounts)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.refresh().await.expect("refresh");

    let raw = fs::read_to_string(&token_path).unwrap();
    let persisted: PersistedToken = serde_json::from_str(&raw).unwrap();
    assert_eq!(persisted.refresh_token, "ROTATED_RT");
}

#[tokio::test]
async fn refresh_4xx_flips_client_to_degraded() {
    // A revoked refresh_token (e.g. previous rotation we failed to
    // persist) should put us in Degraded so the skill speaks the right
    // error instead of looping refresh attempts.
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "DEAD_RT");

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(400).set_body_string(
            r#"{"error":"invalid_grant","error_description":"Refresh token revoked"}"#,
        ))
        .mount(&accounts)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let err = client.refresh().await.expect_err("should fail");
    assert!(matches!(err, SpotifyError::Degraded { .. }));
    assert!(client.is_degraded().await.is_some());
}

#[tokio::test]
async fn lookup_device_filters_by_name() {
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
        .and(header("authorization", "Bearer AT"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devices": [
                {"id": "phone-id", "name": "iPhone", "is_active": true, "type": "Smartphone"},
                {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"},
            ]
        })))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let dev = client
        .lookup_device_by_name("Radiobox")
        .await
        .expect("ok")
        .expect("present");
    assert_eq!(dev.id, "kitchen-id");
    assert!(!dev.is_active);

    let missing = client.lookup_device_by_name("Nope").await.expect("ok");
    assert!(missing.is_none());
}

async fn standard_search_setup() -> (TempDir, std::path::PathBuf, MockServer, MockServer) {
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
    (dir, token_path, accounts, api)
}

#[tokio::test]
async fn search_step1_artist_exact_match_wins() {
    // Top artist name normalises to match query → artist context.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": [
                {"uri": "spotify:artist:BLUR", "name": "Blur", "popularity": 78}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:ALB1", "name": "Blur: The Best Of"}
            ]},
            "playlists": {"items": [
                {"uri": "spotify:playlist:PL1", "name": "90s BritPop",
                 "owner": {"id": "some_user"}}
            ]}
        })))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    match client.search("blur").await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Artist);
            assert_eq!(r.uri, "spotify:artist:BLUR");
        }
        other => panic!("expected Pick(Artist), got {other:?}"),
    }
}

#[tokio::test]
async fn search_step2_spotify_owned_playlist_wins_over_album() {
    // No artist match. Top playlist is Spotify-curated (owner.id ==
    // "spotify") — that's the canonical destination for
    // "release radar" / "daily mix N" queries even when albums
    // also match. The random-owner playlist below has wrong owner.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": []},
            "playlists": {"items": [
                {"uri": "spotify:playlist:USER1", "name": "release radar mix",
                 "owner": {"id": "some_user"}},
                {"uri": "spotify:playlist:OFFICIAL", "name": "Release Radar",
                 "owner": {"id": "spotify"}}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:A1", "name": "Release Radar Songs"}
            ]}
        })))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    match client.search("release radar").await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Playlist);
            assert_eq!(r.uri, "spotify:playlist:OFFICIAL");
        }
        other => panic!("expected Pick(Playlist), got {other:?}"),
    }
}

#[tokio::test]
async fn search_step3_top_album_wins_when_no_official_playlist() {
    // No artist match. No Spotify-curated playlist. Top album wins
    // (covers "park life" → Spotify's relevance ranks Blur's
    // Parklife as albums[0]; we trust that order).
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": [
                {"uri": "spotify:artist:PARK_LANE", "name": "Park Lane"}
            ]},
            "playlists": {"items": [
                {"uri": "spotify:playlist:USER", "name": "park life",
                 "owner": {"id": "some_user"}}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:PARKLIFE", "name": "Parklife"},
                {"uri": "spotify:album:OTHER", "name": "Park Life"}
            ]}
        })))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    match client.search("park life").await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Album);
            assert_eq!(r.uri, "spotify:album:PARKLIFE");
        }
        other => panic!("expected Pick(Album), got {other:?}"),
    }
}

#[tokio::test]
async fn search_step4_fallback_playlist_when_no_album() {
    // No artist match. No Spotify-curated playlist. No album. The
    // last-resort is the top playlist by any owner.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": []},
            "playlists": {"items": [
                {"uri": "spotify:playlist:USER", "name": "some user playlist",
                 "owner": {"id": "some_user"}}
            ]},
            "albums": {"items": []}
        })))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    match client.search("some user playlist").await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Playlist);
            assert_eq!(r.uri, "spotify:playlist:USER");
        }
        other => panic!("expected fallback Pick(Playlist), got {other:?}"),
    }
}

#[tokio::test]
async fn search_zero_results_returns_empty_outcome() {
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": []},
            "albums": {"items": []},
            "playlists": {"items": []}
        })))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let outcome = client.search("nonexistent xyzzy").await.expect("ok");
    assert_eq!(outcome, SearchOutcome::Empty);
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
        .play_context("spotify:album:ALB1", &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_skips_transfer_when_active() {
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

    // Expect ZERO transfer calls.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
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
        .play_context("spotify:playlist:PL1", &device)
        .await
        .expect("play_context");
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
    // gateway rejects without it (verified on UTM 2026-05-15 with
    // HTTP 411 Length Required on /v1/me/player/pause). Wiremock is
    // lenient and accepts either way, so we assert the header
    // explicitly to catch a regression.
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
        .respond_with(ResponseTemplate::new(404).set_body_string(
            r#"{"error":{"status":404,"message":"Device not found"}}"#,
        ))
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
async fn auto_refresh_on_401_retries_request_once() {
    // The retry path the api_request helper guarantees: first call hits
    // 401, second call (after forced refresh) succeeds.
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

    // First request to /v1/me/player/devices: 401.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .and(header("authorization", "Bearer AT"))
        .respond_with(ResponseTemplate::new(401))
        .up_to_n_times(1)
        .mount(&api)
        .await;

    // Second request (post-retry): success.
    Mock::given(method("GET"))
        .and(path_regex(r"^/v1/me/player/devices$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": []})))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let devs = client.lookup_device_by_name("Radiobox").await.expect("ok");
    assert!(devs.is_none());
}
