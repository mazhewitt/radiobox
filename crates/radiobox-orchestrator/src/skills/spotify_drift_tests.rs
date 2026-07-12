//! Wiremock coverage for librespot drift recovery on user-initiated plays
//! (librespot-drift-auto-recovery — `spotify-connect-drift-recovery` +
//! the MODIFIED `spotify-speaker-reclaim` requirement).
//!
//! These drive the real `resolve_and_play` composition through
//! [`dispatch_play_spotify`] with a wiremock Spotify (accounts + Web API), a
//! real `ReclaimClient`/`ForceStopClient` over temp sentinel files, and a
//! simulated host oneshot (a task that waits for the sentinel, then writes
//! the restart-completion stamp). Scenarios:
//!
//! - devices-missing → reclaim → stamp+listed → transfer 500 → transfer 204:
//!   the post-reclaim transfer failure resumes the reclaim window and retries
//!   exactly once more (D3).
//! - stamp never appears → offline error, no transfer/play issued (timeout).
//! - listed → transfer 500 → force-stop trigger → stamp → transfer 204: the
//!   listed-but-drifted presentation recovers via the restart-only trigger,
//!   NOT the credential-restoring reclaim (D4).
//! - ducking carve-out: `pause()` 5xx maps to `Unreachable`, never
//!   `TransferFailed`, so background ducking can't enter drift recovery.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::{AsrFallback, Config};
use crate::server::ServerState;
use crate::skills::spotify::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use crate::spotify::{SpotifyClient, SpotifyError};
use radiobox_voice::skill::IntentVia;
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
        reclaim_enabled: true,
        reclaim_sentinel_path: dir.path().join("reclaim/reclaim.request"),
        // Short window so timeout-path tests stay fast; the poll interval
        // still gives several stamp/device probes within it.
        reclaim_timeout_ms: 1_500,
        reclaim_poll_interval_ms: 20,
        reclaim_cooldown_ms: 50,
        forcestop_enabled: true,
        forcestop_sentinel_path: dir.path().join("reclaim/forcestop.request"),
        forcestop_cooldown_ms: 50,
    }
}

/// Build the context with a wiremock-backed `SpotifyClient` swapped into the
/// state (same pattern as `http/playback.rs` tests).
async fn drift_ctx(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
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
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );

    let base = ServerState::new(test_config(dir)).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client;
    OrchestratorContext::new(Arc::new(inner))
}

/// Simulated host oneshot: wait for `sentinel` to appear, then (after a small
/// restart delay) write the completion stamp next to it.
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

fn play_track_command() -> ResolvedCommand {
    ResolvedCommand {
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
    }
}

async fn mount_track_search(api: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}
            ]}
        })))
        .mount(api)
        .await;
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

/// Spec (spotify-speaker-reclaim): "Transfer failure on the post-reclaim
/// retry is retried within the window" — devices-missing → reclaim →
/// stamp+listed → transfer 500 (zombie) → transfer 204 → play. Exactly two
/// transfer attempts, one play, no spoken error.
#[tokio::test]
async fn post_reclaim_transfer_500_is_retried_within_the_window() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_track_search(&api).await;

    // Device absent on the initial lookup (takeover/wedge), present afterwards.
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

    // First transfer (post-reclaim retry) hits the zombie → 500. Second
    // transfer succeeds. Exactly two — the retry budget is one more, not a loop.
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

    let ctx = drift_ctx(&dir, &accounts, &api).await;
    spawn_host_restart_sim(dir.path().join("reclaim/reclaim.request"));

    let outcome = dispatch_play_spotify(&ctx, &play_track_command(), IntentVia::Llm)
        .await
        .expect("play must succeed after the in-window second retry");
    assert_eq!(outcome.result["state"], "playing");
    assert!(
        dir.path().join("reclaim/reclaim.request").exists(),
        "device-absent path must signal the reclaim trigger"
    );
    assert!(
        !dir.path().join("reclaim/forcestop.request").exists(),
        "the reclaim path must not also fire the force-stop trigger"
    );
}

/// Spec (spotify-speaker-reclaim): "Reclaim does not restore the device
/// within the timeout" — the stamp never appears (host restart never
/// completes), so the offline error is spoken and NO transfer or play is
/// ever issued, even though the (zombie) device stays listed.
#[tokio::test]
async fn missing_stamp_times_out_with_offline_error_and_no_play() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_track_search(&api).await;

    // Initial lookup: absent → reclaim. During the wait the zombie re-registers
    // (listed!) but no completion stamp ever appears.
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
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = drift_ctx(&dir, &accounts, &api).await;
    // No host-restart simulation: the stamp is never written.

    let failure = dispatch_play_spotify(&ctx, &play_track_command(), IntentVia::Llm)
        .await
        .expect_err("must fail when the restart never completes");
    assert_eq!(
        failure.message, "spotify_device_not_found",
        "timeout must take the spoken-offline branch"
    );
}

/// Spec (spotify-connect-drift-recovery): "Listed-but-drifted device recovers
/// within the turn" — device IS listed, transfer 500s, the orchestrator
/// signals the restart-only force-stop trigger (not reclaim), waits for the
/// completion stamp, and retries once successfully.
#[tokio::test]
async fn listed_but_500_recovers_via_forcestop_restart_and_single_retry() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_track_search(&api).await;

    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(&api)
        .await;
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
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let ctx = drift_ctx(&dir, &accounts, &api).await;
    spawn_host_restart_sim(dir.path().join("reclaim/forcestop.request"));

    let outcome = dispatch_play_spotify(&ctx, &play_track_command(), IntentVia::Llm)
        .await
        .expect("listed-but-drifted play must recover within the turn");
    assert_eq!(outcome.result["state"], "playing");
    assert!(
        dir.path().join("reclaim/forcestop.request").exists(),
        "drift recovery must signal the restart-only force-stop trigger"
    );
    assert!(
        !dir.path().join("reclaim/reclaim.request").exists(),
        "drift is not hijack — the credential-restoring reclaim must not fire"
    );
}

/// Spec (spotify-connect-drift-recovery): "Recovery window expires" — the
/// force-stop restart never completes, so the unreachable error is spoken
/// and no further transfer is attempted.
#[tokio::test]
async fn listed_but_500_speaks_unreachable_when_recovery_window_expires() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_track_search(&api).await;

    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(true)))
        .mount(&api)
        .await;
    // Only the initial transfer — the recovery wait must expire without a
    // second attempt (no stamp is ever written).
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = drift_ctx(&dir, &accounts, &api).await;

    let failure = dispatch_play_spotify(&ctx, &play_track_command(), IntentVia::Llm)
        .await
        .expect_err("must fail when the drift restart never completes");
    assert_eq!(
        failure.message, "spotify_unreachable",
        "drift-window expiry must take the spoken-unreachable branch"
    );
}

/// Ducking carve-out (spec: "Ducking calls do not trigger drift recovery"):
/// a `pause()` 5xx surfaces as `Unreachable`, NOT `TransferFailed`, so the
/// background audio-duck path (which calls `pause()` directly and
/// log-and-continues) can never enter the transfer-drift recovery arm.
#[tokio::test]
async fn ducking_pause_5xx_is_unreachable_not_transfer_failed() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .mount(&api)
        .await;

    let ctx = drift_ctx(&dir, &accounts, &api).await;
    let err = ctx
        .state
        .spotify_client
        .pause()
        .await
        .expect_err("pause must fail on 500");
    assert!(
        matches!(err, SpotifyError::Unreachable(_)),
        "pause 5xx must stay Unreachable (got {err:?}) — TransferFailed is \
         reserved for the play transfer step, which is what routes to drift \
         recovery"
    );
    assert!(
        !dir.path().join("reclaim/forcestop.request").exists()
            && !dir.path().join("reclaim/reclaim.request").exists(),
        "a failing pause must not signal any restart trigger"
    );
}
