//! The latest-episode default on the aggregator (ASR-degraded safety-net)
//! path: `dispatch_play_spotify(show = "Hard Fork")` resolves the show,
//! fetches its most-recent episode and plays it as `{"uris": [...]}`, and
//! does exactly what the regex-claim path (`SpotifySkill::play_spotify_handler`)
//! does for the same query, including the show-context fallback when the
//! episode lookup fails. Same harness shape as `spotify_search_fallback_tests.rs`.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::server::ServerState;
use crate::skills::spotify::aggregator::dispatch_play_spotify;
use crate::skills::spotify::SpotifySkill;
use crate::skills::OrchestratorContext;
use crate::spotify::StructuredQuery;
use radiobox_voice::skill::IntentVia;
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

const HEARD: &str = "play the podcast hard fork on spotify";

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

async fn ctx_with(dir: &TempDir, accounts: &MockServer, api: &MockServer) -> OrchestratorContext {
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
    OrchestratorContext::new(Arc::new(inner))
}

/// Mount the show search, the episode lookup (`episodes` answers it) and the
/// device + transfer + play calls.
async fn mount_hard_fork(api: &MockServer, episodes: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("type", "show"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "shows": {"items": [
                {"uri": "spotify:show:HARDFORK", "name": "Hard Fork"}
            ]}
        })))
        .expect(1)
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/shows/HARDFORK/episodes"))
        .respond_with(episodes)
        .expect(1)
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": [
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]})))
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

fn latest_episode_page() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"items": [
        {"uri": "spotify:episode:HF_LATEST", "name": "The Newest Hard Fork"}
    ]}))
}

fn show_query() -> StructuredQuery {
    StructuredQuery {
        show: Some("Hard Fork".to_string()),
        ..Default::default()
    }
}

/// What one path did: the `context_uri` it reported, the JSON body of its
/// `PUT /v1/me/player/play`, and whether the episode lookup was issued.
#[derive(Debug, PartialEq)]
struct Played {
    context_uri: serde_json::Value,
    play_body: serde_json::Value,
    episode_lookup_paths: Vec<String>,
}

async fn played(api: &MockServer, outcome: &radiobox_voice::skill::SkillOutcome) -> Played {
    assert_eq!(outcome.result["state"], "playing");
    let requests = api.received_requests().await.expect("recording on");
    let play = requests
        .iter()
        .find(|r| r.method.as_str() == "PUT" && r.url.path() == "/v1/me/player/play")
        .expect("a PUT /v1/me/player/play was sent");
    let episode_lookup_paths = requests
        .iter()
        .filter(|r| r.url.path().starts_with("/v1/shows/"))
        .map(|r| r.url.path().to_string())
        .collect();
    Played {
        context_uri: outcome.result["context_uri"].clone(),
        play_body: serde_json::from_slice(&play.body).expect("play body is JSON"),
        episode_lookup_paths,
    }
}

/// Aggregator path: `dispatch_play_spotify(show = "Hard Fork")`.
async fn via_aggregator(episodes: ResponseTemplate) -> Played {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_hard_fork(&api, episodes).await;
    let ctx = ctx_with(&dir, &accounts, &api).await;
    let command = ResolvedCommand {
        playable: ResolvedPlayable::PlaySpotify {
            track: None,
            album: None,
            artist: None,
            playlist: None,
            show: Some("Hard Fork".to_string()),
            genre: None,
            year: None,
            episode: None,
            query: None,
        },
        heard_text: HEARD.to_string(),
    };
    let outcome = dispatch_play_spotify(&ctx, &command, IntentVia::Llm)
        .await
        .expect("aggregator show play succeeds");
    played(&api, &outcome).await
}

/// Regex-claim path: `SpotifySkill::play_spotify_handler` with the same query.
async fn via_regex_claim(episodes: ResponseTemplate) -> Played {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    mount_hard_fork(&api, episodes).await;
    let ctx = ctx_with(&dir, &accounts, &api).await;
    let skill = SpotifySkill::new(
        ctx.state.spotify_client.clone(),
        ctx.state.playback.clone(),
    );
    let outcome = skill
        .play_spotify_handler(&ctx, show_query(), HEARD)
        .await
        .expect("regex-claim show play succeeds");
    played(&api, &outcome).await
}

/// The aggregator path resolves the show, fetches the most-recent episode
/// and plays `{"uris": ["spotify:episode:<id>"]}`, exactly as the
/// regex-claim path does.
// spec: spotify-playback/latest-episode-default-is-identical-on-the-aggregator-path
#[tokio::test]
async fn aggregator_show_play_plays_latest_episode_like_regex_claim_path() {
    let aggregator = via_aggregator(latest_episode_page()).await;

    assert_eq!(
        aggregator.episode_lookup_paths,
        vec!["/v1/shows/HARDFORK/episodes".to_string()]
    );
    assert_eq!(
        aggregator.play_body,
        json!({"uris": ["spotify:episode:HF_LATEST"]})
    );
    assert_eq!(aggregator.context_uri, "spotify:episode:HF_LATEST");

    let regex_claim = via_regex_claim(latest_episode_page()).await;
    assert_eq!(aggregator, regex_claim);
}

/// On an episode-lookup failure both paths fall back to playing the show
/// itself as a `context_uri`.
// spec: spotify-playback/latest-episode-default-is-identical-on-the-aggregator-path
#[tokio::test]
async fn aggregator_show_play_falls_back_to_show_context_like_regex_claim_path() {
    let aggregator = via_aggregator(ResponseTemplate::new(500)).await;

    assert_eq!(
        aggregator.play_body["context_uri"],
        "spotify:show:HARDFORK",
        "lookup failure must fall back to the show context: {:?}",
        aggregator.play_body
    );
    assert!(aggregator.play_body.get("uris").is_none());
    assert_eq!(aggregator.context_uri, "spotify:show:HARDFORK");

    let regex_claim = via_regex_claim(ResponseTemplate::new(500)).await;
    assert_eq!(aggregator, regex_claim);
}
