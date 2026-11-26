//! Wiremock coverage for F10 — bare "play spotify" (empty structured query,
//! no freeform query) maps to resume-session, not a validation error.
//! `.scratch/archive/voice-reliability/05-spotify-entity-and-bare-play.md` /
//! `openspec/changes/spotify-bare-play-resume/`.
//!
//! Same harness shape as `spotify_drift_tests.rs`: drives the real
//! `resolve_and_play` composition through [`dispatch_play_spotify`] with a
//! wiremock Spotify (accounts + Web API).

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_partial_json, body_string, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::server::{LastSpotify, ServerState};
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use crate::spotify::ContextKind;
use radiobox_voice::skill::{ClarificationKind, IntentVia, SkillFailureKind};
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
        // Reclaim/force-stop enabled (matching `spotify_drift_tests.rs`) so
        // the cold-replay leg's device-lookup-miss and transfer-5xx recovery
        // tests below exercise the real trigger/wait machinery. Tests that
        // don't need it (device found on the first lookup) are unaffected —
        // the trigger is never signalled unless a lookup miss/transfer-5xx
        // actually occurs.
        reclaim_enabled: true,
        reclaim_sentinel_path: dir.path().join("reclaim/reclaim.request"),
        reclaim_timeout_ms: 1_500,
        reclaim_poll_interval_ms: 20,
        reclaim_cooldown_ms: 50,
        forcestop_enabled: true,
        forcestop_sentinel_path: dir.path().join("reclaim/forcestop.request"),
        forcestop_cooldown_ms: 50,
        ..Config::test_default()
    }
}

/// Simulated host oneshot: wait for `sentinel` to appear, then (after a small
/// restart delay) write the completion stamp next to it. Copied from
/// `spotify_drift_tests.rs`'s helper of the same shape.
fn spawn_host_restart_sim(sentinel: std::path::PathBuf) {
    let stamp = sentinel.parent().unwrap().join("librespot-restart.stamp");
    tokio::spawn(async move {
        for _ in 0..500 {
            if sentinel.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
                std::fs::write(&stamp, "1\n").unwrap();
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
}

/// Build the context with a wiremock-backed `SpotifyClient` swapped into the
/// state (same pattern as `spotify_drift_tests.rs`), optionally pre-seeded
/// with a `last_spotify` per-provider memory record.
async fn bare_play_ctx(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    last_spotify: Option<LastSpotify>,
) -> OrchestratorContext {
    bare_play_ctx_with_config(test_config(dir), dir, accounts, api, last_spotify).await
}

async fn bare_play_ctx_with_config(
    config: Config,
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    last_spotify: Option<LastSpotify>,
) -> OrchestratorContext {
    bare_play_ctx_with_client(config, dir, accounts, api, last_spotify, |client| client).await
}

/// As [`bare_play_ctx_with_config`], with `tune` applied to the
/// wiremock-backed client before it goes into the state.
async fn bare_play_ctx_with_client(
    config: Config,
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    last_spotify: Option<LastSpotify>,
    tune: impl FnOnce(crate::spotify::SpotifyClient) -> crate::spotify::SpotifyClient,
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

    let spotify_client = Arc::new(tune(
        crate::spotify::SpotifyClient::from_token_file(token_path)
            .with_endpoints(accounts.uri(), api.uri()),
    ));

    let base = ServerState::new(config).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client;
    inner.playback.seed_last_spotify_for_test(last_spotify);
    OrchestratorContext::new(Arc::new(inner))
}

/// Bare "play spotify" — no track/album/artist/etc, no freeform query.
fn bare_play_command() -> ResolvedCommand {
    ResolvedCommand {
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
    }
}

fn devices_body(present: bool) -> serde_json::Value {
    if present {
        json!({"devices": [
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})
    } else {
        json!({"devices": []})
    }
}

/// Acceptance (1): entity-less play with a resumable player state resumes —
/// warm `PUT /v1/me/player/play` succeeds (this IS the live Spotify Web API
/// player-state check), so no device lookup / transfer is needed at all.
/// Speaks the "Resuming" confirmation and flips `current_provider`.
// spec: spotify-playback/bare-play-spotify-resumes-a-live-session
#[tokio::test]
async fn bare_play_with_live_session_warm_resumes_and_confirms() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    // SHOULD-FIX 3: assert the warm-resume PUT carries NO body/context — it
    // is a bare `PUT /v1/me/player/play` (Spotify's "resume whatever the
    // account currently has active" call), not a targeted play.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_string(""))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    // No device lookup / transfer should be needed on the warm-resume path.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .expect(0)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;

    let outcome = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect("bare play with a live resumable session must succeed");

    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.result["action"], "resume_session");
    let confirmation = outcome
        .confirmation
        .expect("resume must speak a confirmation");
    assert!(
        confirmation.text.to_lowercase().contains("resuming"),
        "expected a 'Resuming ...' confirmation, got {:?}",
        confirmation.text
    );
    assert_eq!(
        ctx.state.playback.current_provider().await,
        crate::spotify::Provider::Spotify
    );
}

/// Acceptance (1b): warm resume 404s (no live session) but this orchestrator
/// has its own per-provider memory of the last-played Spotify content — cold
/// replay via the existing device-by-name lookup + transfer/play machinery
/// on the kitchen (`Radiobox`) device.
#[tokio::test]
async fn bare_play_with_no_live_session_but_local_memory_cold_replays_on_kitchen_device() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    // Warm resume 404s — no live Connect session.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .mount(&api)
        .await;
    // Device-by-name lookup finds the kitchen device.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(&api)
        .await;
    // Transfer to the kitchen device.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    // Cold-replay play call (uris=[...] — the recorded context was a track).
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let last = LastSpotify {
        uri: "spotify:track:RUTH".to_string(),
        kind: ContextKind::Track,
        name: "Running Up That Hill".to_string(),
        position_ms: None,
    };
    let ctx = bare_play_ctx(&dir, &accounts, &api, Some(last)).await;

    let outcome = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect("bare play must cold-replay the locally-remembered session");

    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.result["action"], "resume_session");
    assert!(outcome.confirmation.is_some());
    assert_eq!(
        ctx.state.playback.current_provider().await,
        crate::spotify::Provider::Spotify
    );
}

/// Acceptance (2): entity-less play with NO resumable session (no live
/// player state, no local memory) speaks the clarification prompt as a
/// successful turn — NOT a validation failure. This is the F10 regression:
/// prior behaviour returned `Err(SkillFailure { kind: Validation, .. })`
/// which the `/listen` handler logs as `orch.recv outcome=validation
/// ok=false` plus a spoken `orch.tts.error`.
#[tokio::test]
async fn bare_play_with_no_session_clarifies_not_validation_error() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;
    // No local memory and the warm-resume 404 means nothing to fall back to
    // — the device lookup / transfer machinery must never be reached.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;

    let outcome = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect("no-session bare play must be an Ok clarify outcome, not an Err failure");

    let follow_up = outcome
        .follow_up
        .expect("must open a clarify follow-up window");
    assert_eq!(follow_up.clarification.kind, ClarificationKind::RepeatThat);
    assert_eq!(follow_up.clarification.skill, "spotify");
    assert!(follow_up
        .clarification
        .prompt_spoken
        .to_lowercase()
        .contains("spotify"));
    // Mutual exclusion the `/listen` executor debug_asserts on: a follow_up
    // outcome must not also carry a `confirmation`.
    assert!(outcome.confirmation.is_none());
}

/// Acceptance (3) regression: a bare-play-shaped query with a real entity
/// (a track) is unaffected — normal search/transfer/play still runs; this
/// merely proves the empty-query branch and the populated-query branch stay
/// disjoint.
#[tokio::test]
async fn play_with_real_entity_is_unaffected_by_bare_play_handling() {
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
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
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

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: Some("running up that hill".to_string()),
            album: None,
            artist: None,
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play running up that hill on spotify".to_string(),
    };

    let outcome = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("real-entity play must succeed unchanged");
    assert_eq!(outcome.result["state"], "playing");
    assert!(
        outcome.result.get("action").is_none(),
        "normal play path must not carry the bare-play 'action' marker"
    );
    assert!(outcome.follow_up.is_none());
}

/// Acceptance (4): a genuine Spotify API error while checking/resuming
/// (a 5xx on the warm-resume call) keeps the existing error mapping —
/// `map_spotify_error_ctx`'s "unreachable" spoken text, NOT the
/// clarification path.
#[tokio::test]
async fn bare_play_api_5xx_during_resume_check_keeps_existing_error_mapping() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;

    let failure = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect_err("a 5xx while checking the resumable session must be a terminal failure");
    assert_eq!(
        failure.message, "spotify_unreachable",
        "5xx during the resume check must take the existing unreachable error mapping"
    );
    assert_eq!(failure.kind, SkillFailureKind::SpotifyUnreachable);
}

/// Critic blocker fix: `spotify-speaker-reclaim`'s requirement ("a
/// user-initiated `play_spotify`" — not narrowed to entity-ful plays) SHALL
/// cover the bare-play cold-replay leg identically to the entity-ful path.
/// Warm resume 404s (no live session), local memory has a remembered
/// context, but the device-by-name lookup misses (hijacked kitchen device)
/// — the orchestrator SHALL trigger reclaim, wait, and retry the cold-replay
/// play exactly once, succeeding once the device re-registers. Mirrors
/// `spotify_drift_tests.rs::post_reclaim_transfer_500_is_retried_within_the_window`'s
/// wiring shape.
// spec: spotify-speaker-reclaim/auto-reclaim-restores-the-device-and-the-retried-play-starts
// spec: spotify-playback/device-hijacked-reclaim-restores-it-and-the-play-retries
#[tokio::test]
async fn bare_play_cold_replay_device_miss_triggers_reclaim_and_retried_play_succeeds() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    // Warm resume 404s — no live Connect session.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .mount(&api)
        .await;

    // Device absent on the initial cold-replay lookup (hijack), present
    // after the simulated reclaim restart.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(false)))
        .up_to_n_times(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(&api)
        .await;

    // Transfer + cold-replay play call succeed once the device is back.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"uris": ["spotify:track:RUTH"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let last = LastSpotify {
        uri: "spotify:track:RUTH".to_string(),
        kind: ContextKind::Track,
        name: "Running Up That Hill".to_string(),
        position_ms: None,
    };
    let ctx = bare_play_ctx(&dir, &accounts, &api, Some(last)).await;
    spawn_host_restart_sim(dir.path().join("reclaim/reclaim.request"));

    let outcome = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect("cold-replay device miss must recover via reclaim and retry");

    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.result["action"], "resume_session");
    assert!(
        dir.path().join("reclaim/reclaim.request").exists(),
        "cold-replay device-lookup miss must signal the reclaim trigger, \
         exactly like the entity-ful play path"
    );
    assert!(
        !dir.path().join("reclaim/forcestop.request").exists(),
        "a device-lookup miss must not also fire the force-stop (drift) trigger"
    );
}

/// Critic blocker fix (drift leg): warm resume 404s, local memory has a
/// remembered context, the device IS listed, but the transfer step 500s
/// (listed-but-drifted librespot). The orchestrator SHALL signal the
/// restart-only force-stop trigger and retry the cold-replay play exactly
/// once, succeeding once librespot restarts. Mirrors
/// `spotify_drift_tests.rs::listed_but_500_recovers_via_forcestop_restart_and_single_retry`.
#[tokio::test]
async fn bare_play_cold_replay_transfer_500_recovers_via_drift_and_retries() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    // Warm resume 404s — no live Connect session.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .mount(&api)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(&api)
        .await;

    // First transfer 500s (drift); second (post-restart) succeeds.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"uris": ["spotify:track:RUTH"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let last = LastSpotify {
        uri: "spotify:track:RUTH".to_string(),
        kind: ContextKind::Track,
        name: "Running Up That Hill".to_string(),
        position_ms: None,
    };
    let ctx = bare_play_ctx(&dir, &accounts, &api, Some(last)).await;
    spawn_host_restart_sim(dir.path().join("reclaim/forcestop.request"));

    let outcome = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect("cold-replay transfer 500 must recover via drift restart and retry");

    assert_eq!(outcome.result["state"], "playing");
    assert!(
        dir.path().join("reclaim/forcestop.request").exists(),
        "cold-replay transfer 5xx must signal the restart-only force-stop \
         (drift) trigger, exactly like the entity-ful play path"
    );
    assert!(
        !dir.path().join("reclaim/reclaim.request").exists(),
        "drift is not hijack — the credential-restoring reclaim must not fire"
    );
}

// ---------------------------------------------------------------------------
// Episode selection on the aggregator path
// (`spotify-playback/episode-selection-is-identical-on-the-aggregator-path`).
// ---------------------------------------------------------------------------

fn show_episode_command(episode: &str) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: None,
            artist: None,
            playlist: None,
            show: Some("Hard Fork".to_string()),
            genre: None,
            year: None,
            episode: Some(episode.to_string()),
            query: None,
        },
        heard_text: format!("play the {episode} episode of hard fork on spotify"),
    }
}

/// Mount search (a Show pick), devices and transfer; the episodes page, the
/// currently-playing read and the play PUT are mounted by each test.
async fn mount_show_search_and_device(api: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "shows": {"items": [{"uri": "spotify:show:HARDFORK", "name": "Hard Fork"}]}
        })))
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;
}

fn three_episodes() -> serde_json::Value {
    json!({"items": [
        {"uri": "spotify:episode:E3", "name": "Ep 3",
         "release_date": "2026-05-30", "release_date_precision": "day"},
        {"uri": "spotify:episode:E2", "name": "Ep 2",
         "release_date": "2026-05-23", "release_date_precision": "day"},
        {"uri": "spotify:episode:E1", "name": "Ep 1",
         "release_date": "2026-05-16", "release_date_precision": "day"},
    ]})
}

// spec: spotify-playback/episode-selection-is-identical-on-the-aggregator-path
#[tokio::test]
async fn aggregator_show_with_previous_selector_plays_the_resolved_episode_uri() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_show_search_and_device(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(three_episodes()))
        .mount(&api)
        .await;
    // Playing E3 -> "previous" selects the next-older entry, E2.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "item": {"uri": "spotify:episode:E3", "name": "Ep 3"}
        })))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"uris": ["spotify:episode:E2"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;
    let outcome = dispatch_play_spotify(&ctx, &show_episode_command("previous"), IntentVia::Llm)
        .await
        .expect("previous selector must play the resolved episode");
    assert_eq!(outcome.result["state"], "playing");
}

// spec: spotify-playback/episode-selection-is-identical-on-the-aggregator-path
#[tokio::test]
async fn aggregator_unrecognised_selector_defaults_to_latest_episode() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_show_search_and_device(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(three_episodes()))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"uris": ["spotify:episode:E3"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;
    dispatch_play_spotify(&ctx, &show_episode_command("zxqv"), IntentVia::Llm)
        .await
        .expect("unclassifiable selector falls back to the latest episode");
}

/// Piper (`POST /speak`) and satellite (`/cancel-ack`, fire-and-forget)
/// doubles, so a test can observe exactly what the orchestrator speaks.
struct SpeechDoubles {
    piper: MockServer,
    satellite: MockServer,
}

impl SpeechDoubles {
    async fn start() -> Self {
        let piper = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/speak"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true, "duration_ms": 1234, "audio_out": "default",
                "voice": "en_GB-northern_english_male-medium", "chars": 28,
            })))
            .mount(&piper)
            .await;
        let satellite = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&satellite)
            .await;
        Self { piper, satellite: satellite }
    }

    fn config(&self, dir: &TempDir) -> Config {
        Config {
            tts_url: self.piper.uri(),
            tts_enabled: true,
            tts_timeout_secs: 5,
            satellite_url: self.satellite.uri(),
            ..test_config(dir)
        }
    }

    /// Every text sent to Piper, in order.
    async fn spoken(&self) -> Vec<String> {
        self.piper
            .received_requests()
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
}

// spec: spotify-playback/previous-with-nothing-playing-speaks-an-error
// spec: spotify-playback/episode-selection-is-identical-on-the-aggregator-path
#[tokio::test]
async fn aggregator_selector_that_resolves_nothing_speaks_not_found_and_does_not_play() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let speech = SpeechDoubles::start().await;
    mount_show_search_and_device(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(three_episodes()))
        .mount(&api)
        .await;
    // Nothing playing -> "previous" cannot resolve.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx_with_config(speech.config(&dir), &dir, &accounts, &api, None).await;
    let failure = dispatch_play_spotify(&ctx, &show_episode_command("previous"), IntentVia::Llm)
        .await
        .expect_err("a selector that resolves nothing must fail, not fall back to latest");
    assert_eq!(failure.kind, SkillFailureKind::ResolveFailed);
    assert_eq!(failure.message, "spotify_episode_not_found");
    assert_eq!(speech.spoken().await, vec!["I couldn't find that episode.".to_string()]);
}

// spec: spotify-playback/coarse-release-date-precision-degrades-date-selection-to-an-error
// spec: spotify-playback/episode-selection-is-identical-on-the-aggregator-path
#[tokio::test]
async fn aggregator_date_selector_on_coarse_precision_show_speaks_by_day_error_and_does_not_play() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let speech = SpeechDoubles::start().await;
    mount_show_search_and_device(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": [
            {"uri": "spotify:episode:E3", "name": "Ep 3",
             "release_date": "2026-05", "release_date_precision": "month"},
            {"uri": "spotify:episode:E2", "name": "Ep 2",
             "release_date": "2026-04", "release_date_precision": "month"},
        ]})))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx_with_config(speech.config(&dir), &dir, &accounts, &api, None).await;
    let failure = dispatch_play_spotify(&ctx, &show_episode_command("yesterday"), IntentVia::Llm)
        .await
        .expect_err("a by-day selector on a month-precision show must fail, not guess");
    assert_eq!(failure.kind, SkillFailureKind::ResolveFailed);
    assert_eq!(failure.message, "spotify_episode_coarse_precision");
    assert_eq!(
        speech.spoken().await,
        vec!["I can't pick an episode by day for that show.".to_string()]
    );
}

// spec: spotify-playback/episode-selection-is-identical-on-the-aggregator-path
#[tokio::test]
async fn aggregator_episode_lookup_failure_falls_back_to_show_context() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_show_search_and_device(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"context_uri": "spotify:show:HARDFORK"})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;
    dispatch_play_spotify(&ctx, &show_episode_command("previous"), IntentVia::Llm)
        .await
        .expect("lookup failure must still start the show context");
}

// ---------------------------------------------------------------------------
// Test-gap unit A071 (spotify-playback): cold replay, resume-check errors,
// selector misses and absolute ordinals, each asserting every clause.
// ---------------------------------------------------------------------------

fn remembered_ruth() -> LastSpotify {
    LastSpotify {
        uri: "spotify:track:RUTH".to_string(),
        kind: ContextKind::Track,
        name: "Running Up That Hill".to_string(),
        position_ms: None,
    }
}

// spec: spotify-playback/bare-play-spotify-cold-replays-this-session-s-last-content
#[tokio::test]
async fn bare_play_cold_replay_transfers_to_kitchen_plays_remembered_track_and_says_resuming() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    // Warm resume (no body) 404s — no live Connect session.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_string(""))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .expect(1..)
        .mount(&api)
        .await;
    // Transfer to the device found by name ("Radiobox" -> kitchen-id).
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .and(body_partial_json(json!({"device_ids": ["kitchen-id"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    // The remembered track is what gets played.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"uris": ["spotify:track:RUTH"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, Some(remembered_ruth())).await;
    let outcome = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect("bare play must cold-replay the remembered content");

    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(
        outcome.confirmation.expect("cold replay speaks a confirmation").text,
        "Resuming Spotify."
    );
    assert_eq!(
        ctx.state.playback.current_provider().await,
        crate::spotify::Provider::Spotify
    );
}

// spec: spotify-playback/a-spotify-api-error-while-checking-a-bare-play-s-resumability-is-mapped-like-any-other-spotify-error
#[tokio::test]
async fn bare_play_resume_check_5xx_speaks_unreachable_without_clarify_or_cold_replay() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let speech = SpeechDoubles::start().await;

    // Only the warm resume is reached; a cold replay would call it again
    // with a body and also look up devices.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .expect(0)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    // Memory is seeded, so a cold replay WOULD be possible on a 404.
    let ctx = bare_play_ctx_with_config(
        speech.config(&dir),
        &dir,
        &accounts,
        &api,
        Some(remembered_ruth()),
    )
    .await;
    let failure = dispatch_play_spotify(&ctx, &bare_play_command(), IntentVia::Llm)
        .await
        .expect_err("a 5xx resume check must be a mapped failure, not a clarify outcome");

    assert_eq!(failure.kind, SkillFailureKind::SpotifyUnreachable);
    assert_eq!(failure.message, "spotify_unreachable");
    assert_eq!(
        speech.spoken().await,
        vec!["Sorry, Spotify isn't reachable right now.".to_string()]
    );
}

// spec: spotify-playback/a-refused-play-that-never-starts-is-a-failure
#[tokio::test]
async fn refused_play_that_never_starts_says_spotify_would_not_play_it() {
    // Pi, 2026-11-23: the search found the track, the play answered 403
    // "Restriction violated" and nothing started. Spotify was reachable, so
    // the spoken error must not say it was not.
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let speech = SpeechDoubles::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:GAM", "name": "Generals And Majors",
                 "album": {"uri": "spotify:album:BLACKSEA", "name": "Black Sea"}}
            ]}
        })))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            r#"{"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#,
        ))
        // The `uris` play and its album retry are both refused.
        .expect(2)
        .mount(&api)
        .await;

    // No librespot `playing` event ever arrives; a short confirmation window
    // keeps the test fast.
    let ctx = bare_play_ctx_with_client(speech.config(&dir), &dir, &accounts, &api, None, |c| {
        c.with_play_confirm_timeout(std::time::Duration::from_millis(50))
    })
    .await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: Some("generals and majors".to_string()),
            album: None,
            artist: Some("xtc".to_string()),
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play generals and majors by xtc on spotify".to_string(),
    };

    let failure = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect_err("a refused play that never starts is a failure");

    assert_eq!(failure.kind, SkillFailureKind::SpotifyPlayFailed);
    assert_eq!(failure.message, "spotify_play_failed");
    assert_eq!(
        speech.spoken().await,
        vec!["Sorry, Spotify wouldn't play that.".to_string()]
    );
}

fn five_episodes() -> serde_json::Value {
    json!({"items": [
        {"uri": "spotify:episode:E5", "name": "Ep 5",
         "release_date": "2026-05-30", "release_date_precision": "day"},
        {"uri": "spotify:episode:E4", "name": "Ep 4",
         "release_date": "2026-05-23", "release_date_precision": "day"},
        {"uri": "spotify:episode:E3", "name": "Ep 3",
         "release_date": "2026-05-16", "release_date_precision": "day"},
    ]})
}

// spec: spotify-playback/absolute-ordinal-indexes-the-newest-first-page
#[tokio::test]
async fn show_with_absolute_ordinal_second_plays_the_second_newest_episode() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_show_search_and_device(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(five_episodes()))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"uris": ["spotify:episode:E4"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx(&dir, &accounts, &api, None).await;
    let outcome = dispatch_play_spotify(&ctx, &show_episode_command("second"), IntentVia::Llm)
        .await
        .expect("an absolute ordinal must play the indexed episode");
    assert_eq!(outcome.result["state"], "playing");
}

// spec: spotify-playback/selector-that-resolves-nothing-speaks-does-not-fall-back-to-latest
#[tokio::test]
async fn show_with_ordinal_beyond_page_speaks_not_found_and_never_plays_latest() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let speech = SpeechDoubles::start().await;
    mount_show_search_and_device(&api).await;
    // Three episodes: "5" is out of range.
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(three_episodes()))
        .mount(&api)
        .await;
    // Any play at all (including the latest, E3) is a failure.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = bare_play_ctx_with_config(speech.config(&dir), &dir, &accounts, &api, None).await;
    let failure = dispatch_play_spotify(&ctx, &show_episode_command("5"), IntentVia::Llm)
        .await
        .expect_err("an out-of-range selector must fail, not fall back to latest");
    assert_eq!(failure.kind, SkillFailureKind::ResolveFailed);
    assert_eq!(failure.message, "spotify_episode_not_found");
    assert_eq!(speech.spoken().await, vec!["I couldn't find that episode.".to_string()]);
}
