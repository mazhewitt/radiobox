//! Wiremock coverage for F10 — bare "play spotify" (empty structured query,
//! no freeform query) maps to resume-session, not a validation error.
//! `.scratch/voice-reliability/05-spotify-entity-and-bare-play.md` /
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

use crate::config::{AsrFallback, Config};
use crate::server::{LastSpotify, ServerState};
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use crate::spotify::ContextKind;
use radiobox_voice::skill::{ClarificationKind, IntentVia, SkillFailureKind};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

fn test_config(dir: &TempDir) -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: dir.path().join("timers.json"),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: dir.path().join("activations"),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_enabled: false,
        skill_picker_kind: crate::skills::PickerKind::Llm,
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: dir.path().join("spotify-token-unused.json"),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        listen_watchdog_ms: 20_000,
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

    let base = ServerState::new(test_config(dir)).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client;
    inner.last_spotify = tokio::sync::RwLock::new(last_spotify);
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
        *ctx.state.current_provider.read().await,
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
        *ctx.state.current_provider.read().await,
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
    assert_eq!(failure.kind, SkillFailureKind::Internal);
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
