//! Skill-routing: `play_spotify` is in the aggregator's tool union, so a
//! turn no skill claims (an ASR-degraded "spotify") can still reach Spotify
//! through the aggregator, while a turn the Spotify keyword regex claims
//! never reaches the aggregator.
//!
//! Offline: a wiremock Ollama answers every `/api/chat` with a
//! `play_spotify` tool call, a wiremock Spotify (accounts + Web API) accepts
//! the resume, and a wiremock resolver answers the catalog probe with a miss.
//! The Ollama URL is read from `OLLAMA_BASE_URL`, so the tests in this
//! binary take `ENV_LOCK` while they hold it.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{
    BbcSkill, CourtesySkill, HelpCatalog, HelpSkill, LlmAggregate, LlmFallthroughSkill, MathsSkill,
    NowPlayingSkill, OrchestratorContext, PlaybackControlSkill, ReclaimSpeakerSkill, RoutePath,
    ShoppingListSkill, SkillRegistry, SkillRouter, SpotifySkill, StopEverythingSkill, TimerSkill,
    WasteCollectionSkill, WeatherSkill, ZoneSwitchSkill,
};
use radiobox_orchestrator::spotify::SpotifyClient;
use radiobox_voice::skill::Utterance;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Harness {
    ctx: OrchestratorContext,
    router: SkillRouter,
    aggregator_tools: Vec<String>,
    ollama: MockServer,
    _accounts: MockServer,
    _api: MockServer,
    _resolver: MockServer,
    _dir: TempDir,
}

/// The registry the orchestrator builds at boot (server.rs), the aggregator
/// assembled from it, and the router over both — with the Spotify skill
/// carrying a wiremock-backed client.
async fn harness() -> Harness {
    let dir = TempDir::new().expect("tempdir");

    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{
                    "function": {
                        "name": "play_spotify",
                        "arguments": {"heard_text": "spot if eye"}
                    }
                }]
            },
            "done": true
        })))
        .mount(&ollama)
        .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.uri());

    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("null"))
        .mount(&resolver)
        .await;

    let accounts = MockServer::start().await;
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
    let api = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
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
    .expect("write token");
    let spotify_client =
        Arc::new(SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()));

    let cfg = Config {
        resolver_url: resolver.uri(),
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
        reclaim_sentinel_path: dir.path().join("reclaim.request"),
        forcestop_sentinel_path: dir.path().join("forcestop.request"),
        ..Config::test_default()
    };
    let base = ServerState::new(cfg).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client.clone();
    let state = Arc::new(inner);
    let ctx = OrchestratorContext::new(state.clone());

    let mut builder = SkillRegistry::builder()
        .skill(Box::new(CourtesySkill::new()))
        .skill(Box::new(NowPlayingSkill::new()))
        .skill(Box::new(PlaybackControlSkill::new()))
        .skill(Box::new(ZoneSwitchSkill::new()))
        .skill(Box::new(BbcSkill::new()))
        .skill(Box::new(SpotifySkill::new(spotify_client, state.playback.clone())))
        .skill(Box::new(ReclaimSpeakerSkill::new()))
        .skill(Box::new(StopEverythingSkill::new()))
        .skill(Box::new(TimerSkill::new()))
        .skill(Box::new(ShoppingListSkill::new()))
        .skill(Box::new(WeatherSkill::new()))
        .skill(Box::new(MathsSkill::new()))
        .skill(Box::new(WasteCollectionSkill::new()));
    let help_catalog = Arc::new(HelpCatalog::from_skills(builder.skills()));
    builder = builder.skill(Box::new(HelpSkill::new(help_catalog)));
    let registry = builder.build();

    let aggregate = LlmAggregate::from_registry(&registry);
    let aggregator_tools = tool_names(aggregate.tools());
    let router = SkillRouter::from_registry(registry, Box::new(LlmFallthroughSkill::new(aggregate)));

    Harness {
        ctx,
        router,
        aggregator_tools,
        ollama,
        _accounts: accounts,
        _api: api,
        _resolver: resolver,
        _dir: dir,
    }
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("tool has name").to_string())
        .collect()
}

/// `/api/chat` requests that offered the aggregator's whole tool union
/// (a scoped per-skill call offers only that skill's tools).
async fn aggregator_requests(ollama: &MockServer, union_len: usize) -> usize {
    ollama
        .received_requests()
        .await
        .expect("request recording on")
        .iter()
        .filter(|r| {
            let body: Value = serde_json::from_slice(&r.body).expect("json body");
            body["tools"].as_array().map(Vec::len) == Some(union_len)
        })
        .count()
}

// spec: skill-routing/aggregator-tool-union-includes-play-spotify
#[tokio::test]
async fn degraded_spotify_utterance_reaches_play_spotify_through_the_aggregator() {
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let h = harness().await;

    assert!(
        h.aggregator_tools.iter().any(|t| t == "play_spotify"),
        "aggregator tool union must contain play_spotify: {:?}",
        h.aggregator_tools
    );

    // "spotify" misheard: no skill's regex claims it.
    let result = h.router.route(&h.ctx, Utterance::text("spot if eye")).await;

    assert_eq!(result.route_path, RoutePath::AggregatorFallthrough);
    // The router attributes the turn to the skill owning the dispatched tool.
    assert_eq!(result.skill_id, "spotify");
    let outcome = result.result.expect("aggregator play_spotify must succeed");
    assert_eq!(outcome.tool.as_deref(), Some("play_spotify"));
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(
        aggregator_requests(&h.ollama, h.aggregator_tools.len()).await,
        1,
        "the turn must be resolved by one aggregator call"
    );
}

// spec: skill-routing/aggregator-tool-union-includes-play-spotify
#[tokio::test]
async fn spotify_keyword_turn_is_claimed_and_never_reaches_the_aggregator() {
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let h = harness().await;

    let result = h
        .router
        .route(&h.ctx, Utterance::text("play radiohead on spotify"))
        .await;

    assert_eq!(result.route_path, RoutePath::Claimed);
    assert_eq!(result.skill_id, "spotify");
    let outcome = result.result.expect("claimed spotify turn must succeed");
    assert_eq!(outcome.tool.as_deref(), Some("play_spotify"));
    assert_eq!(
        aggregator_requests(&h.ollama, h.aggregator_tools.len()).await,
        0,
        "a Spotify-claimed turn must never send the aggregator's tool union"
    );
}
