//! Spotify playback: restarting with no active Spotify session. The Web API
//! answers the seek with HTTP 404, `SpotifyClient::restart_track()` returns
//! `Err(SpotifyError::NoActiveSession)`, and a voice "restart" while Spotify
//! is the current provider speaks "nothing's playing on Spotify".
//!
//! Spotify (accounts + Web API) and Piper are wiremock servers; the spoken
//! text is read back from the requests Piper received.

use std::sync::Arc;

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, PlaybackControlSkill};
use radiobox_orchestrator::spotify::{Provider, SpotifyClient, SpotifyError};
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Rig {
    _dir: TempDir,
    api: MockServer,
    piper: MockServer,
    state: Arc<ServerState>,
}

/// State with a wiremock Spotify whose seek answers 404 (no active
/// session), a capturing Piper, and `current_provider = Spotify`.
async fn rig() -> Rig {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let piper = MockServer::start().await;
    let satellite = MockServer::start().await;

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
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .and(query_param("position_ms", "0"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 1000, "audio_out": "default",
            "voice": "en_GB-northern_english_male-medium", "chars": 10,
        })))
        .mount(&piper)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&satellite)
        .await;

    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        })
        .to_string(),
    )
    .unwrap();
    let spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );

    let cfg = Config {
        dry_run: false,
        tts_url: piper.uri(),
        tts_enabled: true,
        tts_timeout_secs: 5,
        satellite_url: satellite.uri(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        spotify_token_path: dir.path().join("spotify-token-unused.json"),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        shelly_credentials: None,
        reclaim_enabled: false,
        ..Config::test_default()
    };
    let base = ServerState::new(cfg).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc refs"));
    inner.spotify_client = spotify_client;
    inner.playback.seed_provider_for_test(Provider::Spotify);
    Rig { _dir: dir, api, piper, state: Arc::new(inner) }
}

async fn seek_count(api: &MockServer) -> usize {
    api.received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/v1/me/player/seek")
        .count()
}

async fn spoken_texts(piper: &MockServer) -> Vec<String> {
    piper
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/speak")
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .filter_map(|b| b["text"].as_str().map(str::to_string))
        .collect()
}

// spec: spotify-playback/restart-with-no-active-session-surfaces-a-typed-error
#[tokio::test]
async fn restart_with_no_active_spotify_session_returns_no_active_session_and_speaks_nothing_playing(
) {
    let rig = rig().await;

    // WHEN the orchestrator calls restart_track() with no active session,
    // THEN the Web API answers 404 AND restart_track() returns NoActiveSession.
    let direct = rig.state.spotify_client.restart_track().await;
    assert!(
        matches!(direct, Err(SpotifyError::NoActiveSession)),
        "404 on seek must map to NoActiveSession, got {direct:?}"
    );
    assert_eq!(seek_count(&rig.api).await, 1, "restart_track must PUT the seek once");

    // AND the orchestrator surfaces a spoken "nothing's playing on Spotify".
    let ctx = OrchestratorContext::new(rig.state.clone());
    let skill = PlaybackControlSkill::new();
    let utt = Utterance::text("restart");
    let claim = skill
        .claim(&ctx, &utt)
        .await
        .expect("playback control must claim 'restart'");
    let failure = skill
        .dispatch(&ctx, &utt, claim)
        .await
        .expect_err("restart with no active session must fail");
    assert!(
        failure.message.contains("spotify_no_active_session"),
        "failure must name the typed cause: {}",
        failure.message
    );
    assert_eq!(seek_count(&rig.api).await, 2, "voice restart must hit the Spotify seek");
    assert_eq!(
        spoken_texts(&rig.piper).await,
        vec!["nothing's playing on Spotify".to_string()],
        "the orchestrator must speak the no-session sentence"
    );
}
