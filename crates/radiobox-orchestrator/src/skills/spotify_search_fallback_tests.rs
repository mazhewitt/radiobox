//! Wiremock coverage for F6 — the structured-search fallback ladder.
//! `.scratch/archive/voice-reliability/05-spotify-entity-and-bare-play.md` /
//! `openspec/changes/spotify-search-fallback-ladder/`.
//!
//! Loki evidence (2026-07-25): a title-only extraction ("play music fashion
//! film on spotify" → `track="music fashion film"`, no `artist`) hit
//! `search_structured`'s single field-filtered attempt, came back Empty, and
//! the turn ended in `unknown_entity` — even though the same track resolved
//! fine 19 minutes later via a free-text search with the artist name
//! ("charli xcx"). This exercises the fix at the full `dispatch_play_spotify`
//! level (search → device lookup → transfer → play), same harness shape as
//! `spotify_bare_play_tests.rs` / `spotify_drift_tests.rs`.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::server::ServerState;
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use radiobox_voice::skill::IntentVia;
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

fn test_config(dir: &TempDir) -> Config {
    Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        spotify_token_path: dir.path().join("spotify-token-unused.json"),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        shelly_credentials: None,
        reclaim_sentinel_path: dir.path().join("reclaim/reclaim.request"),
        reclaim_timeout_ms: 1_500,
        reclaim_poll_interval_ms: 20,
        reclaim_cooldown_ms: 50,
        forcestop_sentinel_path: dir.path().join("reclaim/forcestop.request"),
        forcestop_cooldown_ms: 50,
        ..Config::test_default()
    }
}

/// Build the context with a wiremock-backed `SpotifyClient` swapped into the
/// state (same pattern as `spotify_bare_play_tests.rs`).
async fn ctx_with(dir: &TempDir, accounts: &MockServer, api: &MockServer) -> OrchestratorContext {
    ctx_with_config(dir, accounts, api, test_config(dir)).await
}

/// As `ctx_with`, with Piper pointed at `tts` so the spoken error text is
/// observable as the `text` of the `POST /speak` body.
async fn ctx_with_tts(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    tts: &MockServer,
) -> OrchestratorContext {
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 10, "audio_out": "default",
            "voice": "test", "chars": 1,
        })))
        .mount(tts)
        .await;
    let config = Config {
        tts_url: tts.uri(),
        tts_enabled: true,
        tts_timeout_secs: 5,
        satellite_url: tts.uri(),
        ..test_config(dir)
    };
    ctx_with_config(dir, accounts, api, config).await
}

/// Every text Piper was asked to speak, in order.
async fn spoken_texts(tts: &MockServer) -> Vec<String> {
    tts.received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/speak")
        .map(|r| {
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            body["text"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

/// Every `/v1/search` request's `q` parameter, in order.
async fn search_queries(api: &MockServer) -> Vec<String> {
    api.received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/v1/search")
        .map(|r| {
            r.url
                .query_pairs()
                .find(|(k, _)| k == "q")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        })
        .collect()
}

async fn ctx_with_config(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    config: Config,
) -> OrchestratorContext {
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        serde_json::to_string(&json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        }))
        .unwrap(),
    )
    .unwrap();

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expires_in": 3600,
            "token_type": "Bearer",
        })))
        .mount(accounts)
        .await;

    let spotify_client = Arc::new(
        crate::spotify::SpotifyClient::from_token_file(token_path)
            .with_endpoints(accounts.uri(), api.uri()),
    );

    let base = ServerState::new(config).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client;
    OrchestratorContext::new(Arc::new(inner))
}

fn devices_body() -> serde_json::Value {
    json!({"devices": [
        {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
    ]})
}

fn mount_device_and_play(api: &MockServer) -> impl std::future::Future<Output = ()> + '_ {
    async move {
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(devices_body()))
            .mount(api)
            .await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(api)
            .await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(api)
            .await;
    }
}

/// The F6 turn: "play music fashion film on spotify" — NO artist extracted
/// (per the Loki `9ab74a74` diagnosis). Structured search
/// (`track:"music fashion film"`) returns an empty tracks page; the
/// free-text retry (`music fashion film`, same `type=track`) returns the
/// real track. Exactly two `/v1/search` calls, in order, and the turn plays.
// spec: spotify-playback/structured-search-miss-falls-back-to-a-free-text-retry-f6-replay
#[tokio::test]
async fn f6_replay_structured_miss_freetext_hit_plays() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track"))
        .and(query_param("q", "track:\"music fashion film\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": []}
        })))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track"))
        .and(query_param("q", "music fashion film"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:MFF", "name": "Music Fashion Film"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    mount_device_and_play(&api).await;

    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: Some("music fashion film".to_string()),
            album: None,
            artist: None,
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play music fashion film on spotify.".to_string(),
    };

    let outcome = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("free-text fallback rung must resolve the F6 replay track");

    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.result["context_uri"], "spotify:track:MFF");
}

/// A structured search that hits on the first attempt must NOT issue a
/// second `/v1/search` call — the wiremock `.expect(1)` on the sole mounted
/// `/v1/search` matcher fails the test if a second request is sent.
// spec: spotify-playback/a-structured-search-hit-does-not-trigger-the-free-text-retry
#[tokio::test]
async fn structured_hit_issues_exactly_one_search_call() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    mount_device_and_play(&api).await;

    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: Some("running up that hill".to_string()),
            album: None,
            artist: Some("placebo".to_string()),
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play running up that hill by placebo on spotify".to_string(),
    };

    let outcome = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("structured hit must play without a second search call");
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(
        search_queries(&api).await,
        vec!["track:\"running up that hill\" artist:placebo".to_string()],
        "exactly one structured search, no free-text retry"
    );
    // The picked track is the one sent to the play call.
    let play_bodies: Vec<serde_json::Value> = api
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player/play")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(play_bodies.len(), 1);
    assert!(
        play_bodies[0].to_string().contains("spotify:track:RUTH"),
        "play body must carry the picked track: {}",
        play_bodies[0]
    );
}

/// Both the structured AND the free-text rung come back empty — the
/// existing "I couldn't find anything for ..." NoResults error is
/// unchanged (no third rung, no silent success).
// spec: spotify-playback/no-matching-content-for-a-spotify-query
// spec: spotify-playback/both-the-structured-and-free-text-searches-miss
#[tokio::test]
async fn both_rungs_empty_keeps_existing_no_results_error() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": []}
        })))
        .mount(&api)
        .await;
    // No device/play calls should ever be reached.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body()))
        .expect(0)
        .mount(&api)
        .await;

    let tts = MockServer::start().await;
    let ctx = ctx_with_tts(&dir, &accounts, &api, &tts).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: Some("nonexistent xyzzy".to_string()),
            album: None,
            artist: None,
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play nonexistent xyzzy on spotify".to_string(),
    };

    let failure = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect_err("both rungs empty must still be the NoResults spoken error");
    assert_eq!(failure.message, "spotify_no_results");
    assert_eq!(
        search_queries(&api).await,
        vec![
            "track:\"nonexistent xyzzy\"".to_string(),
            "nonexistent xyzzy".to_string()
        ],
        "structured then free-text, and no third search"
    );
    assert_eq!(
        spoken_texts(&tts).await,
        vec!["I couldn't find anything for nonexistent xyzzy on Spotify.".to_string()]
    );
}

/// Regression vs F10: a bare "play spotify" (empty structured query, no
/// freeform query) never calls the search ladder at all — it resumes/
/// clarifies before search is ever reached.
// spec: spotify-playback/bare-play-spotify-resumes-a-live-session
#[tokio::test]
async fn bare_play_does_not_invoke_the_search_ladder() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    // No live session, no local memory: warm resume 404s, nothing to
    // cold-replay — the clarify branch. `/v1/search` must never be hit.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: None,
            artist: None,
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play spotify".to_string(),
    };

    let outcome = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("bare play with nothing to resume must be an Ok clarify outcome");
    assert!(outcome.follow_up.is_some());
}

/// BLOCKER regression (critic review): a show-dominant query with a stray
/// secondary field (e.g. a hallucinated `artist`) must NOT let the
/// free-text rung garble the `type=show` query. `build_search_query`
/// short-circuits show-dominant queries to JUST the show name; if
/// `build_freetext_query` didn't mirror that short-circuit, the free-text
/// rendering would differ from the structured one (`"Hard Fork"` vs `"Hard
/// Fork some hallucinated person"`), defeating the skip-when-identical
/// guard and sending a broadened `type=show` relevance search that could
/// match a DIFFERENT show and play its latest episode — a wrong-content
/// state change. A single generic `/v1/search` mock with `.expect(1)`
/// fails the test if a second search is ever issued, regardless of its
/// query string.
// spec: spotify-playback/a-show-dominant-search-with-a-stray-secondary-field-never-issues-a-garbled-free-text-retry
#[tokio::test]
async fn show_dominant_stray_field_structured_miss_sends_no_second_search() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "shows": {"items": []}
        })))
        .expect(1)
        .mount(&api)
        .await;
    // No device/play calls should ever be reached — this must terminate in
    // the existing zero-result error, not a play.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body()))
        .expect(0)
        .mount(&api)
        .await;

    let tts = MockServer::start().await;
    let ctx = ctx_with_tts(&dir, &accounts, &api, &tts).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: None,
            // Stray hallucinated field alongside a dominant `show` — the
            // scoped LLM is not supposed to emit this, but the ladder must
            // stay safe if it does.
            artist: Some("some hallucinated person".to_string()),
            playlist: None,
            show: Some("Hard Fork".to_string()),
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play the podcast Hard Fork on spotify".to_string(),
    };

    let failure = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect_err("show-dominant miss with a stray field must stay a NoResults error");
    assert_eq!(failure.message, "spotify_no_results");
    assert_eq!(search_queries(&api).await, vec!["Hard Fork".to_string()]);
    assert_eq!(
        spoken_texts(&tts).await,
        vec!["I couldn't find anything for Hard Fork on Spotify.".to_string()]
    );
}

/// SHOULD-FIX 1 (critic review): the freetext ladder also covers `album`
/// searches, not just `track`. Structured `album:"Sam's Town"` misses;
/// free-text `Sam's Town` (same `type=album`) hits.
// spec: spotify-playback/a-structured-album-search-misses-and-the-free-text-retry-finds-it
#[tokio::test]
async fn album_freetext_hit_plays() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "album"))
        .and(query_param("q", "album:\"Sam's Town\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "albums": {"items": []}
        })))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "album"))
        .and(query_param("q", "Sam's Town"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "albums": {"items": [
                {"uri": "spotify:album:SAMS_TOWN", "name": "Sam's Town"}
            ]}
        })))
        .expect(1)
        .mount(&api)
        .await;
    mount_device_and_play(&api).await;

    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: Some("Sam's Town".to_string()),
            artist: None,
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play the Sam's Town album on spotify".to_string(),
    };

    let outcome = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("album freetext fallback rung must resolve the album");
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.result["context_uri"], "spotify:album:SAMS_TOWN");
}

/// SHOULD-FIX 1 (critic review): a misheard-artist shape — structured
/// `track:"X" artist:Y` misses, and the free-text rung (`X Y`, artist
/// still poisoning the query) ALSO misses. This documents that the ladder
/// does not attempt a third, artist-stripped rung: a genuinely wrong
/// artist stays a `NoResults` error, same as before this change.
#[tokio::test]
async fn track_with_misheard_artist_both_rungs_miss_returns_existing_error() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track"))
        .and(query_param(
            "q",
            "track:\"music fashion film\" artist:\"wrong artist\"",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": []}
        })))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "track"))
        .and(query_param("q", "music fashion film wrong artist"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": []}
        })))
        .expect(1)
        .mount(&api)
        .await;

    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: Some("music fashion film".to_string()),
            album: None,
            artist: Some("wrong artist".to_string()),
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play music fashion film by wrong artist on spotify".to_string(),
    };

    let failure = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect_err("both rungs missing on a poisoned artist must stay the existing error");
    assert_eq!(failure.message, "spotify_no_results");
}

// --- Sound-alike artist ack (search-improvements/16) -----------------------

/// Dispatch "play love cat on spotify" (artist-only) against `artists`.
async fn dispatch_artist_only(artists: serde_json::Value) -> radiobox_voice::skill::SkillOutcome {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "artist,album,playlist"))
        .and(query_param("q", "love cat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": artists},
            "albums": {"items": [
                {"uri": "spotify:album:LITERAL", "name": "Love Cat Songs"}
            ]},
            "playlists": {"items": []}
        })))
        .expect(1)
        .mount(&api)
        .await;
    mount_device_and_play(&api).await;

    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: None,
            artist: Some("love cat".to_string()),
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play love cat on spotify".to_string(),
    };
    dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("artist-only play resolves")
}

// spec: spotify-playback/a-sound-alike-artist-plays-and-is-named
#[tokio::test]
async fn phonetic_artist_pick_plays_and_names_the_artist() {
    let outcome = dispatch_artist_only(json!([
        {"uri": "spotify:artist:LOVECATS", "name": "Lovecats", "popularity": 20},
        {"uri": "spotify:artist:LUVCAT", "name": "Luvcat", "popularity": 60}
    ]))
    .await;
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.result["context_uri"], "spotify:artist:LUVCAT");
    let spoken = outcome.confirmation.expect("phonetic pick is named aloud");
    assert_eq!(spoken.text, "Playing Luvcat");
}

// spec: spotify-playback/an-exact-artist-match-beats-a-sound-alike
#[tokio::test]
async fn exact_artist_pick_stays_silent() {
    let outcome = dispatch_artist_only(json!([
        {"uri": "spotify:artist:LOVECAT", "name": "Love Cat", "popularity": 5}
    ]))
    .await;
    assert_eq!(outcome.result["context_uri"], "spotify:artist:LOVECAT");
    assert!(
        outcome.confirmation.is_none(),
        "the music itself is the ack for an exact pick: {:?}",
        outcome.confirmation
    );
}

/// Dispatch "play love cat on spotify" (artist-only) against a full
/// artist/album/playlist search response.
async fn dispatch_love_cat_against(
    artists: serde_json::Value,
    albums: serde_json::Value,
    playlists: serde_json::Value,
) -> radiobox_voice::skill::SkillOutcome {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "artist,album,playlist"))
        .and(query_param("q", "love cat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": artists},
            "albums": {"items": albums},
            "playlists": {"items": playlists}
        })))
        .expect(1)
        .mount(&api)
        .await;
    mount_device_and_play(&api).await;

    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: None,
            artist: Some("love cat".to_string()),
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play love cat on spotify".to_string(),
    };
    dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("artist-only play resolves")
}

/// No exact and no Double Metaphone artist ("Lovecats", "Lovecat Tribute"
/// are near, not sound-alike): each fallback step, Spotify-owned playlist
/// → top album → first playlist, is taken in order, and none is announced.
// spec: spotify-playback/no-exact-or-sound-alike-artist-keeps-the-fallback
#[tokio::test]
async fn no_exact_or_soundalike_artist_walks_the_fallback_silently() {
    let near_misses = json!([
        {"uri": "spotify:artist:LOVECATS", "name": "Lovecats", "popularity": 20},
        {"uri": "spotify:artist:TRIBUTE", "name": "Lovecat Tribute", "popularity": 50}
    ]);
    let album = json!([{"uri": "spotify:album:LITERAL", "name": "Love Cat Songs"}]);
    let user_playlist = json!({"uri": "spotify:playlist:USER", "name": "love cat vibes",
                               "owner": {"id": "some_user"}});
    let spotify_playlist = json!({"uri": "spotify:playlist:EDITORIAL", "name": "Love Cat Mix",
                                  "owner": {"id": "spotify"}});

    let cases = [
        // Spotify-owned playlist beats the album and an earlier user playlist.
        (album.clone(), json!([user_playlist, spotify_playlist]), "spotify:playlist:EDITORIAL", "playlist"),
        // No Spotify-owned playlist: the top album.
        (album.clone(), json!([user_playlist]), "spotify:album:LITERAL", "album"),
        // No album either: the first playlist.
        (json!([]), json!([user_playlist]), "spotify:playlist:USER", "playlist"),
    ];
    for (albums, playlists, want_uri, want_type) in cases {
        let outcome = dispatch_love_cat_against(near_misses.clone(), albums, playlists).await;
        assert_eq!(outcome.result["state"], "playing");
        assert_eq!(outcome.result["context_uri"], want_uri);
        assert_eq!(outcome.result["context_type"], want_type);
        assert!(
            outcome.confirmation.is_none(),
            "a fallback pick is not announced ({want_uri}): {:?}",
            outcome.confirmation
        );
    }
}
