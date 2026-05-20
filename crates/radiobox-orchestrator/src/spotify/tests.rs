//! Unit tests for the SpotifyClient. Token storage + ranking are
//! testable without an HTTP server; everything else uses wiremock to
//! stand in for accounts.spotify.com / api.spotify.com.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_json, header, method, path, path_regex, query_param};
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
async fn search_track_field_picks_top_track() {
    // track + artist → type=track, picks the top track.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track"))
        .and(query_param(
            "q",
            "track:\"running up that hill\" artist:placebo",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:RUTH_PLACEBO",
                 "name": "Running Up That Hill (A Deal with God)"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        track: Some("running up that hill".to_string()),
        artist: Some("placebo".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Track);
            assert_eq!(r.uri, "spotify:track:RUTH_PLACEBO");
        }
        other => panic!("expected Pick(Track), got {other:?}"),
    }
}

#[tokio::test]
async fn search_album_field_picks_top_album() {
    // album + artist → type=album, picks the top album. Spec'd URL:
    // q=album:"white album" artist:"the beatles" (both whitespace
    // values quoted).
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "album"))
        .and(query_param(
            "q",
            "album:\"white album\" artist:\"the beatles\"",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "albums": {"items": [
                {"uri": "spotify:album:WHITE", "name": "The Beatles (White Album)"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        album: Some("white album".to_string()),
        artist: Some("the beatles".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Album);
            assert_eq!(r.uri, "spotify:album:WHITE");
        }
        other => panic!("expected Pick(Album), got {other:?}"),
    }
}

#[tokio::test]
async fn search_artist_only_uses_bare_query() {
    // Spec scenario "User asks to play an artist": artist field
    // alone → bare `q=` (no `artist:` prefix) against
    // type=artist,album,playlist, legacy heuristic picks the artist
    // exact match.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "artist,album,playlist"))
        .and(query_param("q", "the Beatles"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": [
                {"uri": "spotify:artist:BEATLES", "name": "The Beatles"}
            ]},
            "albums": {"items": []},
            "playlists": {"items": []}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        artist: Some("the Beatles".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Artist);
            assert_eq!(r.uri, "spotify:artist:BEATLES");
        }
        other => panic!("expected Pick(Artist), got {other:?}"),
    }
}

#[tokio::test]
async fn search_playlist_field_prefers_spotify_owner() {
    // playlist-only → type=playlist, prefers Spotify-owned playlist.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "playlist"))
        .and(query_param("q", "release radar"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "playlists": {"items": [
                {"uri": "spotify:playlist:USER1", "name": "release radar mix",
                 "owner": {"id": "some_user"}},
                {"uri": "spotify:playlist:OFFICIAL", "name": "Release Radar",
                 "owner": {"id": "spotify"}}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        playlist: Some("release radar".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Playlist);
            assert_eq!(r.uri, "spotify:playlist:OFFICIAL");
        }
        other => panic!("expected Pick(Playlist), got {other:?}"),
    }
}

#[tokio::test]
async fn search_genre_and_year_picks_top_album_over_playlist() {
    // genre + year → type=track,album. Spec scenario says "top
    // album, else top track". This MUST take precedence over the
    // legacy heuristic's Spotify-owned-playlist preference — if a
    // Spotify-owned playlist appears in the response (Spotify
    // sometimes returns playlists even when type=track,album hides
    // them in practice, but the response shape can carry them),
    // genre/year still picks the album.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track,album"))
        .and(query_param("q", "genre:jazz year:1960-1969"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "playlists": {"items": [
                {"uri": "spotify:playlist:OFFICIAL_JAZZ", "name": "Best Jazz",
                 "owner": {"id": "spotify"}}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:JAZZ60S", "name": "Kind of Blue"}
            ]},
            "tracks": {"items": [
                {"uri": "spotify:track:ANY", "name": "Some Jazz Track"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        genre: Some("jazz".to_string()),
        year: Some("1960-1969".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Album);
            assert_eq!(r.uri, "spotify:album:JAZZ60S");
        }
        other => panic!("expected Pick(Album), got {other:?}"),
    }
}

#[tokio::test]
async fn search_genre_only_falls_back_to_top_track_when_no_album() {
    // Spec: "picks the top album (else the top track if no album)".
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track,album"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "albums": {"items": []},
            "tracks": {"items": [
                {"uri": "spotify:track:TOPJAZZ", "name": "Top Jazz Track"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        genre: Some("jazz".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Track);
            assert_eq!(r.uri, "spotify:track:TOPJAZZ");
        }
        other => panic!("expected Pick(Track), got {other:?}"),
    }
}

#[tokio::test]
async fn search_explicit_album_marker_picks_top_album() {
    // Spec scenario `Explicit album marker — "play the X album on Spotify"`:
    // utterance "Hey jarvis play the Sam's Town Album on Spotify" → the
    // LLM emits `album="Sam's Town"` (marker noun stripped, original
    // case preserved). The structured search must build
    // `q=album:"Sam's Town"&type=album` and resolve to the top album.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "album"))
        .and(query_param("q", "album:\"Sam's Town\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "albums": {"items": [
                {"uri": "spotify:album:SAMS_TOWN", "name": "Sam's Town"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        album: Some("Sam's Town".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Album);
            assert_eq!(r.uri, "spotify:album:SAMS_TOWN");
        }
        other => panic!("expected Pick(Album), got {other:?}"),
    }
}

#[tokio::test]
async fn search_explicit_playlist_marker_picks_top_playlist() {
    // Spec scenario `Explicit playlist marker — "play the X playlist on Spotify"`:
    // utterance "play the 'best of the Killers' playlist on Spotify" →
    // LLM emits `playlist="best of the Killers"` (marker noun stripped,
    // original case preserved). Spotify's `playlist:` filter isn't
    // documented, so the search builder emits a bare
    // `q=best of the Killers&type=playlist`. Resolver prefers the
    // Spotify-owned playlist when present.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "playlist"))
        .and(query_param("q", "best of the Killers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "playlists": {"items": [
                {"uri": "spotify:playlist:USER1", "name": "best of the killers (mine)",
                 "owner": {"id": "some_user"}},
                {"uri": "spotify:playlist:OFFICIAL", "name": "This Is The Killers",
                 "owner": {"id": "spotify"}}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        playlist: Some("best of the Killers".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Playlist);
            assert_eq!(r.uri, "spotify:playlist:OFFICIAL");
        }
        other => panic!("expected Pick(Playlist), got {other:?}"),
    }
}

#[tokio::test]
async fn search_explicit_track_marker_picks_top_track() {
    // Spec scenario `Explicit track marker without the word "spotify"`:
    // utterance "play the track Wet Dream by Wet Leg" → LLM emits
    // `track="Wet Dream", artist="Wet Leg"`. Search builds
    // `q=track:"Wet Dream" artist:"Wet Leg"&type=track`.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track"))
        .and(query_param(
            "q",
            "track:\"Wet Dream\" artist:\"Wet Leg\"",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:WET_DREAM", "name": "Wet Dream"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        track: Some("Wet Dream".to_string()),
        artist: Some("Wet Leg".to_string()),
        ..Default::default()
    };
    match client.search_structured(&q).await.expect("ok") {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Track);
            assert_eq!(r.uri, "spotify:track:WET_DREAM");
        }
        other => panic!("expected Pick(Track), got {other:?}"),
    }
}

#[tokio::test]
async fn search_freeform_fallback_uses_legacy_heuristic() {
    // No structured fields, just `query` → type=artist,album,playlist;
    // legacy cascade picks artist-exact-match.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "artist,album,playlist"))
        .and(query_param("q", "blur"))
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
        .expect(1)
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
async fn search_zero_results_with_field_returns_empty_outcome() {
    // track field set, but Spotify returns nothing → Empty.
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": []}
        })))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let q = StructuredQuery {
        track: Some("nonexistent xyzzy".to_string()),
        ..Default::default()
    };
    let outcome = client.search_structured(&q).await.expect("ok");
    assert_eq!(outcome, SearchOutcome::Empty);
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
        .play_context("spotify:album:ALB1", &ContextKind::Album, &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_always_transfers() {
    // Even when is_active == true, the client MUST issue the transfer call
    // (PUT /v1/me/player with play: false) before the play call.
    // This guards against Connect drift where Spotify reports the Radiobox
    // device as active while playback would actually route to the user's phone.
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

    // Expect exactly ONE transfer call with the correct body shape.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .and(body_json(json!({ "device_ids": ["kitchen-id"], "play": false })))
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
    // Spec scenario: phone is the most recently focused Connect device
    // (is_active=true); Radiobox is present but is_active=false. The
    // lookup_device_by_name + play_context chain MUST transfer focus to
    // the Radiobox device (kitchen-id) — not the phone — before playing.
    // This is the motivating multi-device-household regression for
    // always-transfer: the old is_active skip would have parked playback
    // on the phone.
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

    // The transfer MUST target kitchen-id (not phone-id, which is the
    // active device). play: false suppresses the documented restart
    // side-effect of /v1/me/player.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .and(body_json(json!({ "device_ids": ["kitchen-id"], "play": false })))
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
    assert!(!device.is_active, "Radiobox should be reported inactive — the phone is focused");
    client
        .play_context("spotify:album:ALB2", &ContextKind::Album, &device)
        .await
        .expect("play_context");
}

#[tokio::test]
async fn play_context_track_uses_uris_body() {
    // ContextKind::Track switches the body shape from
    // {"context_uri": "..."} to {"uris": ["..."]}. Sending a track URI
    // as context_uri returns HTTP 400 from the real Spotify API.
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
    // Inverse of the track test: album/playlist/artist URIs go via
    // {"context_uri": "..."}. The body_json matcher asserts the
    // request body exactly.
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

// ── Task 6.1 / 6.3: next(), previous(), restart_track() ─────────────────────

async fn setup_with_device(
    device_id: &str,
    device_name: &str,
) -> (TempDir, std::path::PathBuf, MockServer, MockServer) {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    // Token refresh mock
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;
    // Device lookup mock
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devices": [
                {"id": device_id, "name": device_name, "is_active": true, "type": "Speaker"}
            ]
        })))
        .mount(&api)
        .await;
    (dir, token_path, accounts, api)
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

// ---------------------------------------------------------------------------
// for_prompt_assembly constructor — no WARN on construction
// ---------------------------------------------------------------------------

#[test]
fn for_prompt_assembly_does_not_warn() {
    use std::sync::{Arc, Mutex};
    use tracing::Level;
    use tracing::subscriber::with_default;
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;

    #[derive(Default)]
    struct CaptureLayer {
        events: Arc<Mutex<Vec<(Level, &'static str, String)>>>,
    }
    impl<S: tracing::Subscriber> Layer<S> for CaptureLayer {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            struct V(String);
            impl tracing::field::Visit for V {
                fn record_debug(
                    &mut self,
                    _f: &tracing::field::Field,
                    v: &dyn std::fmt::Debug,
                ) {
                    use std::fmt::Write;
                    let _ = write!(&mut self.0, "{:?} ", v);
                }
            }
            let mut v = V(String::new());
            event.record(&mut v);
            let meta = event.metadata();
            self.events
                .lock()
                .unwrap()
                .push((*meta.level(), meta.target(), v.0));
        }
    }

    let captured: Arc<Mutex<Vec<(Level, &'static str, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let layer = CaptureLayer {
        events: Arc::clone(&captured),
    };
    let subscriber = tracing_subscriber::registry().with(layer);

    with_default(subscriber, || {
        let _ = SpotifyClient::for_prompt_assembly();
    });

    let events = captured.lock().unwrap();
    let spotify_warns: Vec<_> = events
        .iter()
        .filter(|(l, tgt, _)| *l == Level::WARN && *tgt == "spotify")
        .collect();
    assert!(
        spotify_warns.is_empty(),
        "for_prompt_assembly() must not emit any spotify-target WARN; got: {:?}",
        spotify_warns
    );
}

