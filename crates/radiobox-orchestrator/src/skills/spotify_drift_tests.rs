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

use crate::config::Config;
use crate::server::ServerState;
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use crate::spotify::{SpotifyClient, SpotifyError};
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
        ..Config::test_default()
    }
}

/// Build the context with a wiremock-backed `SpotifyClient` swapped into the
/// state (same pattern as `http/playback.rs` tests).
async fn drift_ctx(dir: &TempDir, accounts: &MockServer, api: &MockServer) -> OrchestratorContext {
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
// spec: spotify-speaker-reclaim/auto-reclaim-restores-the-device-and-the-retried-play-starts
// spec: spotify-speaker-reclaim/transfer-failure-on-the-post-reclaim-retry-is-retried-within-the-window
// spec: spotify-playback/device-hijacked-reclaim-restores-it-and-the-play-retries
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

/// Spec (spotify-speaker-reclaim): "Reclaim does not restore the device
/// within the timeout" — every clause in one test: the device is missing,
/// the reclaim never completes (no stamp), the offline text is spoken
/// verbatim (observed at a Piper double), and no transfer or play is issued.
// spec: spotify-speaker-reclaim/reclaim-does-not-restore-the-device-within-the-timeout
#[tokio::test]
async fn reclaim_timeout_speaks_kitchen_speaker_offline_and_issues_no_play() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_track_search(&api).await;

    let piper = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 1234, "audio_out": "default",
            "voice": "en_GB-northern_english_male-medium", "chars": 45,
        })))
        .mount(&piper)
        .await;
    let satellite = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&satellite)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices_body(false)))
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
        .mount(&accounts)
        .await;
    let config = Config {
        tts_url: piper.uri(),
        tts_enabled: true,
        tts_timeout_secs: 5,
        satellite_url: satellite.uri(),
        ..test_config(&dir)
    };
    let base = ServerState::new(config).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );
    let ctx = OrchestratorContext::new(Arc::new(inner));
    // No host-restart simulation: the completion stamp is never written.

    let failure = dispatch_play_spotify(&ctx, &play_track_command(), IntentVia::Llm)
        .await
        .expect_err("must fail when reclaim does not restore the device");
    assert_eq!(failure.message, "spotify_device_not_found");
    assert!(
        dir.path().join("reclaim/reclaim.request").exists(),
        "the missing device must trigger a reclaim first"
    );

    let spoken: Vec<String> = piper
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/speak")
        .map(|r| {
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            body["text"].as_str().unwrap_or_default().to_string()
        })
        .collect();
    assert_eq!(
        spoken,
        vec!["The kitchen speaker isn't online for Spotify.".to_string()]
    );
}

/// Spec (spotify-connect-drift-recovery): "Listed-but-drifted device recovers
/// within the turn" — device IS listed, transfer 500s, the orchestrator
/// signals the restart-only force-stop trigger (not reclaim), waits for the
/// completion stamp, and retries once successfully.
// spec: spotify-connect-drift-recovery/listed-but-drifted-device-recovers-within-the-turn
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
// spec: spotify-connect-drift-recovery/recovery-window-expires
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
