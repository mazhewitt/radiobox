//! Bare "play spotify" (cold-replay recovery, nothing-to-resume clarify) and
//! show episode selection ("previous", "yesterday", lookup-failure fallback),
//! each driven end-to-end through [`dispatch_play_spotify`] against a wiremock
//! Spotify (accounts + Web API), with Piper/satellite doubles so the spoken
//! text is observable. Same harness shape as `spotify_bare_play_tests.rs`.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_partial_json, body_string, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::server::{LastSpotify, ServerState};
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::OrchestratorContext;
use crate::spotify::{ContextKind, Provider};
use radiobox_voice::skill::{ClarificationKind, IntentVia, SkillFailureKind};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

const OFFLINE: &str = "The kitchen speaker isn't online for Spotify.";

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
        reclaim_timeout_ms: 1_500,
        reclaim_poll_interval_ms: 20,
        reclaim_cooldown_ms: 50,
        forcestop_enabled: true,
        forcestop_sentinel_path: dir.path().join("reclaim/forcestop.request"),
        forcestop_cooldown_ms: 50,
        ..Config::test_default()
    }
}

/// Piper (`POST /speak`) and satellite doubles, so a test sees every spoken text.
struct Speech {
    piper: MockServer,
    satellite: MockServer,
}

impl Speech {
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
        Self { piper, satellite }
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

async fn ctx_with(
    speech: &Speech,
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
    let base = ServerState::new(speech.config(dir)).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client;
    inner.playback.seed_last_spotify_for_test(last_spotify);
    OrchestratorContext::new(Arc::new(inner))
}

/// Simulated host oneshot: once `sentinel` appears, write the restart stamp.
fn spawn_host_restart_sim(sentinel: std::path::PathBuf) {
    let stamp = sentinel.parent().unwrap().join("librespot-restart.stamp");
    tokio::spawn(async move {
        for _ in 0..500 {
            if sentinel.exists() {
                std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
                std::fs::write(&stamp, "1\n").unwrap();
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
}

fn spotify_command(track: Option<&str>, show: Option<&str>, episode: Option<&str>, heard: &str) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: track.map(str::to_string),
            album: None,
            artist: None,
            playlist: None,
            show: show.map(str::to_string),
            genre: None,
            year: None,
            episode: episode.map(str::to_string),
            query: None,
        },
        heard_text: heard.to_string(),
    }
}

fn bare_play() -> ResolvedCommand {
    spotify_command(None, None, None, "play spotify")
}

fn hard_fork(episode: &str) -> ResolvedCommand {
    spotify_command(None, Some("Hard Fork"), Some(episode), "play hard fork on spotify")
}

fn remembered_ruth() -> LastSpotify {
    LastSpotify {
        uri: "spotify:track:RUTH".to_string(),
        kind: ContextKind::Track,
        name: "Running Up That Hill".to_string(),
        position_ms: None,
    }
}

fn devices(present: bool) -> serde_json::Value {
    if present {
        json!({"devices": [
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})
    } else {
        json!({"devices": []})
    }
}

async fn mount_warm_resume_404(api: &MockServer) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_string(""))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(api)
        .await;
}

async fn mount_remembered_play(api: &MockServer, times: u64) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_partial_json(json!({"uris": ["spotify:track:RUTH"]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(times)
        .mount(api)
        .await;
}

// --- cold-replay recovery ---------------------------------------------------

/// Hijacked: the kitchen device is absent; reclaim fires, the device returns,
/// the cold-replay play is retried exactly once, "Resuming Spotify." is
/// spoken as the confirmation and the provider flips to Spotify.
// spec: spotify-playback/bare-play-spotify-cold-replay-recovers-a-hijacked-drifted-kitchen-device-exactly-like-an-entity-ful-play
#[tokio::test]
async fn bare_play_cold_replay_hijacked_device_reclaims_retries_once_and_says_resuming() {
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    mount_warm_resume_404(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices(false)))
        .up_to_n_times(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices(true)))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    mount_remembered_play(&api, 1).await;

    let ctx = ctx_with(&speech, &dir, &accounts, &api, Some(remembered_ruth())).await;
    spawn_host_restart_sim(dir.path().join("reclaim/reclaim.request"));
    let outcome = dispatch_play_spotify(&ctx, &bare_play(), IntentVia::Llm)
        .await
        .expect("hijacked cold replay recovers");

    assert!(dir.path().join("reclaim/reclaim.request").exists());
    assert!(!dir.path().join("reclaim/forcestop.request").exists());
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.confirmation.expect("confirmation").text, "Resuming Spotify.");
    assert!(outcome.follow_up.is_none());
    assert_eq!(ctx.state.playback.current_provider().await, Provider::Spotify);
}

/// Drifted: the device is listed but its transfer 5xxs; the force-stop
/// trigger fires, the retry succeeds, "Resuming Spotify." and provider flip.
// spec: spotify-playback/bare-play-spotify-cold-replay-recovers-a-hijacked-drifted-kitchen-device-exactly-like-an-entity-ful-play
#[tokio::test]
async fn bare_play_cold_replay_drifted_device_forcestops_retries_once_and_says_resuming() {
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    mount_warm_resume_404(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices(true)))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(500))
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
    mount_remembered_play(&api, 1).await;

    let ctx = ctx_with(&speech, &dir, &accounts, &api, Some(remembered_ruth())).await;
    spawn_host_restart_sim(dir.path().join("reclaim/forcestop.request"));
    let outcome = dispatch_play_spotify(&ctx, &bare_play(), IntentVia::Llm)
        .await
        .expect("drifted cold replay recovers");

    assert!(dir.path().join("reclaim/forcestop.request").exists());
    assert!(!dir.path().join("reclaim/reclaim.request").exists());
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(outcome.confirmation.expect("confirmation").text, "Resuming Spotify.");
    assert_eq!(ctx.state.playback.current_provider().await, Provider::Spotify);
}

/// Mount a kitchen device that never comes back, then dispatch `command`;
/// returns what was spoken and the failure.
async fn never_recovering_device(
    command: ResolvedCommand,
    last: Option<LastSpotify>,
) -> (Vec<String>, radiobox_voice::skill::SkillFailure, bool) {
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    if last.is_some() {
        mount_warm_resume_404(&api).await;
    } else {
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "tracks": {"items": [{"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}]}
            })))
            .mount(&api)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices(false)))
        .mount(&api)
        .await;
    mount_remembered_play(&api, 0).await;
    let ctx = ctx_with(&speech, &dir, &accounts, &api, last).await;
    let failure = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect_err("no device within the timeout is a terminal failure");
    let reclaimed = dir.path().join("reclaim/reclaim.request").exists();
    (speech.spoken().await, failure, reclaimed)
}

/// Recovery that never completes speaks the same terminal offline error as
/// the entity-ful path, not a clarification.
// spec: spotify-playback/bare-play-spotify-cold-replay-recovers-a-hijacked-drifted-kitchen-device-exactly-like-an-entity-ful-play
#[tokio::test]
async fn bare_play_cold_replay_unrecovered_device_speaks_same_offline_error_as_entity_play() {
    let (bare_spoken, bare_failure, bare_reclaimed) =
        never_recovering_device(bare_play(), Some(remembered_ruth())).await;
    let entity = spotify_command(Some("running up that hill"), None, None, "play running up that hill on spotify");
    let (entity_spoken, entity_failure, entity_reclaimed) = never_recovering_device(entity, None).await;

    assert!(bare_reclaimed && entity_reclaimed);
    assert_eq!(bare_spoken, vec![OFFLINE.to_string()]);
    assert_eq!(bare_spoken, entity_spoken);
    assert_eq!(bare_failure.kind, entity_failure.kind);
    assert_eq!(bare_failure.message, entity_failure.message);
    assert_ne!(bare_failure.kind, SkillFailureKind::Validation);
}

// --- nothing to resume ------------------------------------------------------

// spec: spotify-playback/bare-play-spotify-with-nothing-to-resume-opens-a-clarification-not-a-validation-error
#[tokio::test]
async fn bare_play_with_nothing_to_resume_clarifies_with_exact_prompt_and_speaks_no_error() {
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    mount_warm_resume_404(&api).await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices(true)))
        .expect(0)
        .mount(&api)
        .await;

    let ctx = ctx_with(&speech, &dir, &accounts, &api, None).await;
    let outcome = dispatch_play_spotify(&ctx, &bare_play(), IntentVia::Llm)
        .await
        .expect("nothing to resume is a successful clarify turn, not a Validation failure");

    let follow_up = outcome.follow_up.expect("opens a clarification follow-up");
    assert_eq!(follow_up.clarification.prompt_spoken, "What would you like to play on Spotify?");
    assert_eq!(follow_up.clarification.kind, ClarificationKind::RepeatThat);
    assert!(outcome.confirmation.is_none());
    assert!(
        speech.spoken().await.is_empty(),
        "no error TTS may fire for this turn"
    );
}

// --- episode selection ------------------------------------------------------

async fn mount_show_and_device(api: &MockServer, page: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "shows": {"items": [{"uri": "spotify:show:HARDFORK", "name": "Hard Fork"}]}
        })))
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(page)
        .expect(1)
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices(true)))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;
}

/// Mount the kitchen-device play PUT expecting exactly `body`.
async fn mount_play_expecting(api: &MockServer, body: serde_json::Value) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "kitchen-id"))
        .and(body_partial_json(body))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(api)
        .await;
}

async fn play_body(api: &MockServer) -> serde_json::Value {
    let requests = api.received_requests().await.unwrap();
    let plays: Vec<_> = requests
        .iter()
        .filter(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player/play")
        .collect();
    assert_eq!(plays.len(), 1, "exactly one play");
    serde_json::from_slice(&plays[0].body).unwrap()
}

fn ep(id: &str, date: &str) -> serde_json::Value {
    json!({"uri": format!("spotify:episode:{id}"), "name": id,
           "release_date": date, "release_date_precision": "day"})
}

// spec: spotify-playback/previous-selects-the-older-neighbour-of-the-playing-episode
#[tokio::test]
async fn previous_reads_currently_playing_and_plays_the_older_neighbour() {
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    let page = json!({"items": [ep("E5", "2026-05-30"), ep("E4", "2026-05-23"), ep("E3", "2026-05-16")]});
    mount_show_and_device(&api, ResponseTemplate::new(200).set_body_json(page)).await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .and(query_param("additional_types", "episode"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "item": {"uri": "spotify:episode:E4", "name": "E4"}
        })))
        .expect(1)
        .mount(&api)
        .await;
    mount_play_expecting(&api, json!({"uris": ["spotify:episode:E3"]})).await;

    let ctx = ctx_with(&speech, &dir, &accounts, &api, None).await;
    let outcome = dispatch_play_spotify(&ctx, &hard_fork("previous"), IntentVia::Llm)
        .await
        .expect("previous plays the older neighbour");
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(play_body(&api).await, json!({"uris": ["spotify:episode:E3"]}));
}

// spec: spotify-playback/yesterday-selects-the-episode-released-on-or-before-yesterday
#[tokio::test]
async fn yesterday_plays_the_episode_released_on_yesterday() {
    // Spec GIVEN: today 2026-05-31 -> yesterday 2026-05-30.
    let given_today = chrono::NaiveDate::from_ymd_opt(2026, 5, 31).unwrap();
    assert_eq!(
        crate::episode_selector::date::parse_relative_date("yesterday", given_today),
        chrono::NaiveDate::from_ymd_opt(2026, 5, 30)
    );

    // Dispatch reads the real local date, so the page is dated relative to it:
    // one released today (too new), one yesterday, one older.
    let today = chrono::Local::now().date_naive();
    let day = |n: i64| (today - chrono::Duration::days(n)).format("%Y-%m-%d").to_string();
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    let page = json!({"items": [ep("TODAY", &day(0)), ep("YDAY", &day(1)), ep("OLDER", &day(3))]});
    mount_show_and_device(&api, ResponseTemplate::new(200).set_body_json(page)).await;
    mount_play_expecting(&api, json!({"uris": ["spotify:episode:YDAY"]})).await;

    let ctx = ctx_with(&speech, &dir, &accounts, &api, None).await;
    let outcome = dispatch_play_spotify(&ctx, &hard_fork("yesterday"), IntentVia::Llm)
        .await
        .expect("yesterday plays yesterday's episode");
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(play_body(&api).await, json!({"uris": ["spotify:episode:YDAY"]}));
}

/// Both lookup-failure shapes (5xx and an empty `items` page) play the show
/// context on the kitchen device.
// spec: spotify-playback/episode-list-lookup-failure-falls-back-to-the-show-context
#[tokio::test]
async fn episode_list_lookup_failure_or_empty_page_plays_the_show_context() {
    for page in [
        ResponseTemplate::new(503),
        ResponseTemplate::new(200).set_body_json(json!({"items": []})),
    ] {
        let dir = TempDir::new().unwrap();
        let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
        mount_show_and_device(&api, page).await;
        mount_play_expecting(&api, json!({"context_uri": "spotify:show:HARDFORK"})).await;

        let ctx = ctx_with(&speech, &dir, &accounts, &api, None).await;
        let outcome = dispatch_play_spotify(&ctx, &hard_fork("previous"), IntentVia::Llm)
            .await
            .expect("lookup failure still starts the show");
        assert_eq!(outcome.result["state"], "playing");
        assert_eq!(play_body(&api).await["context_uri"], "spotify:show:HARDFORK");
        api.verify().await;
    }
}

// --- device lookup ----------------------------------------------------------

/// Every Spotify Web API request the double saw, as "METHOD path?device_id=..".
async fn api_calls(api: &MockServer) -> Vec<String> {
    api.received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| {
            let device = r
                .url
                .query_pairs()
                .find(|(k, _)| k == "device_id")
                .map(|(_, v)| format!("?device_id={v}"))
                .unwrap_or_default();
            format!("{} {}{}", r.method, r.url.path(), device)
        })
        .collect()
}

/// Two plays in a row: each one looks the device up by name first, picks the
/// `Radiobox` entry out of a list that also holds another device, and plays on
/// the id that lookup returned. The second lookup returns a NEW id, so a cached
/// id from the first play would show up on the second play call.
// spec: spotify-playback/device-lookup-precedes-every-play
#[tokio::test]
async fn every_play_looks_the_radiobox_device_up_first_and_never_reuses_its_id() {
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [{"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}]}
        })))
        .mount(&api)
        .await;
    for (id, times) in [("kitchen-id-1", Some(1)), ("kitchen-id-2", None)] {
        let mock = Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
                {"id": "phone-id", "name": "Maz's iPhone", "is_active": true, "type": "Smartphone"},
                {"id": id, "name": "Radiobox", "is_active": false, "type": "Speaker"}
            ]})));
        match times {
            Some(n) => mock.up_to_n_times(n).mount(&api).await,
            None => mock.mount(&api).await,
        }
    }
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    mount_remembered_play(&api, 2).await;

    let ctx = ctx_with(&speech, &dir, &accounts, &api, None).await;
    let command = spotify_command(Some("running up that hill"), None, None, "play running up that hill on spotify");
    for _ in 0..2 {
        dispatch_play_spotify(&ctx, &command, IntentVia::Llm).await.expect("play succeeds");
    }

    let calls: Vec<String> = api_calls(&api)
        .await
        .into_iter()
        .filter(|c| c.contains("/v1/me/player"))
        .collect();
    assert_eq!(
        calls,
        vec![
            "GET /v1/me/player/devices",
            "PUT /v1/me/player",
            "PUT /v1/me/player/play?device_id=kitchen-id-1",
            "GET /v1/me/player/devices",
            "PUT /v1/me/player",
            "PUT /v1/me/player/play?device_id=kitchen-id-2",
        ]
    );
    let transfers: Vec<serde_json::Value> = api
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player")
        .map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()["device_ids"].clone())
        .collect();
    assert_eq!(transfers, vec![json!(["kitchen-id-1"]), json!(["kitchen-id-2"])]);
}

/// A user-initiated play finds no `Radiobox` device, the reclaim fires but the
/// device never re-registers: the exact offline sentence is spoken and neither
/// the transfer nor the play request is ever issued.
// spec: spotify-playback/device-not-found-and-reclaim-fails-returns-a-spoken-error
#[tokio::test]
async fn device_missing_and_reclaim_failing_speaks_offline_and_issues_no_transfer_or_play() {
    let dir = TempDir::new().unwrap();
    let (accounts, api, speech) = (MockServer::start().await, MockServer::start().await, Speech::start().await);
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tracks": {"items": [{"uri": "spotify:track:RUTH", "name": "Running Up That Hill"}]}
        })))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices(false)))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;

    let ctx = ctx_with(&speech, &dir, &accounts, &api, None).await;
    let command = spotify_command(Some("running up that hill"), None, None, "play running up that hill on spotify");
    let failure = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect_err("no device after reclaim is a terminal failure");

    assert!(dir.path().join("reclaim/reclaim.request").exists(), "a reclaim was attempted");
    assert_eq!(speech.spoken().await, vec![OFFLINE.to_string()]);
    assert_eq!(failure.message, "spotify_device_not_found");
    let puts: Vec<String> = api_calls(&api).await.into_iter().filter(|c| c.starts_with("PUT")).collect();
    assert!(puts.is_empty(), "no transfer or play may be issued, saw {puts:?}");
}
