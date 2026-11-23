//! The two privilege-separated librespot host triggers are independent
//! (`spotify-degraded-stop`): a degraded user stop signals only the
//! restart-only force-stop sentinel, and a `DeviceNotFound` play signals only
//! the credential-restoring reclaim sentinel. Both triggers are enabled and
//! share one sentinel directory, as on the Pi.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::server::ServerState;
use crate::skills::playback_control::dispatch_playback;
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use crate::skills::spotify::SpotifySkill;
use crate::spotify::{Provider, SpotifyClient};
use radiobox_voice::skill::{IntentVia, Skill, SkillFailureKind, Utterance};
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};

/// Both host triggers installed: reclaim and force-stop enabled, each with its
/// own sentinel in the shared reclaim directory.
fn both_triggers_config(dir: &TempDir) -> Config {
    Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        // Missing token file: the Spotify client is degraded.
        spotify_token_path: dir.path().join("spotify-token-missing.json"),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        shelly_credentials: None,
        reclaim_enabled: true,
        reclaim_sentinel_path: reclaim_sentinel(dir),
        reclaim_timeout_ms: 300,
        reclaim_poll_interval_ms: 20,
        reclaim_cooldown_ms: 50,
        forcestop_enabled: true,
        forcestop_sentinel_path: forcestop_sentinel(dir),
        forcestop_cooldown_ms: 50,
        ..Config::test_default()
    }
}

fn reclaim_sentinel(dir: &TempDir) -> std::path::PathBuf {
    dir.path().join("reclaim/reclaim.request")
}

fn forcestop_sentinel(dir: &TempDir) -> std::path::PathBuf {
    dir.path().join("reclaim/forcestop.request")
}

// spec: spotify-degraded-stop/force-stop-and-reclaim-are-independent-triggers
#[tokio::test]
async fn degraded_stop_signals_only_forcestop() {
    let dir = TempDir::new().unwrap();
    let base = ServerState::new(both_triggers_config(&dir)).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.playback.seed_provider_for_test(Provider::Spotify);
    let ctx = OrchestratorContext::new(Arc::new(inner));
    assert!(ctx.state.spotify_client.is_degraded().await.is_some());

    let stop = ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::Stop),
        heard_text: "stop".to_string(),
    };
    let outcome = dispatch_playback(&ctx, &stop, IntentVia::Regex)
        .await
        .expect("degraded stop is served by the force-stop fallback");

    assert_eq!(outcome.result["outcome"], "degraded_force_stop");
    assert!(
        forcestop_sentinel(&dir).exists(),
        "a degraded stop must signal the force-stop sentinel"
    );
    assert!(
        !reclaim_sentinel(&dir).exists(),
        "a degraded stop must not signal the credential-restoring reclaim"
    );
}

// spec: spotify-degraded-stop/force-stop-and-reclaim-are-independent-triggers
#[tokio::test]
async fn device_not_found_play_signals_only_reclaim() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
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
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}
            ]}
        })))
        .mount(&api)
        .await;
    // The kitchen device is never listed: DeviceNotFound.
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": []})))
        .mount(&api)
        .await;

    let base = ServerState::new(both_triggers_config(&dir)).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );
    let ctx = OrchestratorContext::new(Arc::new(inner));

    let play = ResolvedCommand {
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
    // The device never returns, so the play fails; only the trigger matters.
    let _ = dispatch_play_spotify(&ctx, &play, IntentVia::Llm).await;

    assert!(
        reclaim_sentinel(&dir).exists(),
        "a DeviceNotFound play must signal the reclaim sentinel"
    );
    assert!(
        !forcestop_sentinel(&dir).exists(),
        "a DeviceNotFound play must not signal the force-stop sentinel"
    );
}

/// Every text the orchestrator sent to the Piper double, in order.
async fn spoken_texts(piper: &MockServer) -> Vec<String> {
    piper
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

// spec: spotify-degraded-stop/degraded-play-still-speaks-the-authorisation-error-unchanged
#[tokio::test]
async fn degraded_play_speaks_not_authorised_and_signals_no_trigger() {
    let dir = TempDir::new().unwrap();
    let piper = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 1234, "audio_out": "default",
            "voice": "en_GB-northern_english_male-medium", "chars": 41,
        })))
        .mount(&piper)
        .await;
    let satellite = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&satellite)
        .await;
    let config = Config {
        tts_url: piper.uri(),
        tts_enabled: true,
        tts_timeout_secs: 5,
        satellite_url: satellite.uri(),
        ..both_triggers_config(&dir)
    };
    let state = ServerState::new(config).expect("state");
    let ctx = OrchestratorContext::new(state);
    assert!(ctx.state.spotify_client.is_degraded().await.is_some());

    // The keyword-claimed skill path, as the router runs it.
    let skill = SpotifySkill::new(
        ctx.state.spotify_client.clone(),
        ctx.state.playback.clone(),
    );
    let utt = Utterance::text("play the Beatles on Spotify");
    let claim = skill.claim(&ctx, &utt).await.expect("spotify keyword claims");
    let failure = skill
        .dispatch(&ctx, &utt, claim)
        .await
        .expect_err("play cannot be served on a dead token");
    assert_eq!(failure.kind, SkillFailureKind::SpotifyUnauthorised);

    // The aggregator path for the same request.
    let play = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: None,
            artist: Some("the Beatles".to_string()),
            playlist: None,
            show: None,
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: "play the Beatles on Spotify".to_string(),
    };
    let failure = dispatch_play_spotify(&ctx, &play, IntentVia::Llm)
        .await
        .expect_err("play cannot be served on a dead token");
    assert_eq!(failure.kind, SkillFailureKind::SpotifyUnauthorised);

    let authorisation_error = "Sorry, Spotify isn't authorised right now.".to_string();
    assert_eq!(
        spoken_texts(&piper).await,
        vec![authorisation_error.clone(), authorisation_error]
    );
    assert!(
        !forcestop_sentinel(&dir).exists(),
        "a degraded play must not signal the force-stop trigger"
    );
    assert!(
        !reclaim_sentinel(&dir).exists(),
        "a degraded play must not signal the reclaim trigger"
    );
}
