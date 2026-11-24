//! playback: a voice "rewind 1 minute" (`seek_relative` with `delta_s == -60`)
//! while a Spotify track plays at 90 s of 200 s reads the position from
//! `GET /v1/me/player/currently-playing`, PUTs an absolute seek to 30 000 ms
//! on the librespot device, and speaks "rewound 1 minute".
//!
//! Spotify (accounts + Web API), Piper and the satellite are wiremock
//! servers; the seek and the spoken text are read back from what they
//! received.

use std::sync::Arc;

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, PlaybackControlSkill};
use radiobox_orchestrator::spotify::{Provider, SpotifyClient};
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Rig {
    _dir: TempDir,
    api: MockServer,
    piper: MockServer,
    state: Arc<ServerState>,
}

/// State with `current_provider = Spotify`, a Web API whose track plays at
/// 90 s of 200 s on the librespot device "Radiobox", and a capturing Piper.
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
            {"id": "librespot-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}
        ]})))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "is_playing": true,
            "progress_ms": 90000,
            "item": {
                "name": "Come Together",
                "duration_ms": 200000,
                "artists": [{"name": "The Beatles"}],
                "album": {"name": "Abbey Road"}
            }
        })))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .respond_with(ResponseTemplate::new(204))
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
            "scopes": "user-modify-playback-state user-read-currently-playing",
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

async fn requests_to(api: &MockServer, verb: &str, route: &str) -> Vec<wiremock::Request> {
    api.received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.method.as_str() == verb && r.url.path() == route)
        .collect()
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

// spec: playback/seek-relative-60-while-a-spotify-track-plays-at-90s
#[tokio::test]
async fn rewind_one_minute_on_spotify_at_90s_reads_currently_playing_seeks_to_30000_and_speaks_rewound() {
    let rig = rig().await;
    let ctx = OrchestratorContext::new(rig.state.clone());
    let skill = PlaybackControlSkill::new();
    let utt = Utterance::text("rewind 1 minute");

    let claim = skill.claim(&ctx, &utt).await.expect("playback control claims the rewind");
    let outcome = skill.dispatch(&ctx, &utt, claim).await.expect("seek succeeds");
    assert_eq!(outcome.result["delta_s"], json!(-60), "{}", outcome.result);

    // THEN the position is read from currently-playing (not /v1/me/player).
    assert_eq!(
        requests_to(&rig.api, "GET", "/v1/me/player/currently-playing").await.len(),
        1,
        "the progress must be read from currently-playing"
    );
    assert!(
        requests_to(&rig.api, "GET", "/v1/me/player").await.is_empty(),
        "the full player state must not be read"
    );

    // AND exactly one absolute seek to 30 000 ms on the librespot device.
    let seeks = requests_to(&rig.api, "PUT", "/v1/me/player/seek").await;
    assert_eq!(seeks.len(), 1, "one seek PUT");
    let query: Vec<(String, String)> = seeks[0]
        .url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert!(
        query.contains(&("position_ms".to_string(), "30000".to_string())),
        "seek query: {query:?}"
    );
    assert!(
        query.contains(&("device_id".to_string(), "librespot-id".to_string())),
        "seek query: {query:?}"
    );

    // AND the spoken confirmation is "rewound 1 minute".
    let spoken = match outcome.confirmation {
        Some(c) => vec![c.text],
        None => spoken_texts(&rig.piper).await,
    };
    assert_eq!(spoken, vec!["rewound 1 minute".to_string()]);
}
