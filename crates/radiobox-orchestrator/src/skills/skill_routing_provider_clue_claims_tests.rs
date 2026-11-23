//! skill-routing: provider-clue claims (BBC keyword, Spotify keyword set),
//! the exact generic-BBC vocabulary, and `before`-driven claim precedence —
//! routed end to end through a `SkillRouter` built over the real skills, with
//! a picker attached whose mock LLM counts every call it receives.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    BbcSkill, OrchestratorContext, PickerConfig, PlaybackControlSkill, RoutePath, SkillRegistry,
    SkillRouter, SpotifySkill,
};
use crate::config::Config;
use crate::resolve::contracts::{contract, ContractExt};
use crate::server::ServerState;

fn test_ctx(dir: &tempfile::TempDir, resolver_url: String) -> OrchestratorContext {
    let cfg = Config {
        resolver_url,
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
    OrchestratorContext::new(ServerState::new(cfg).expect("state"))
}

/// Counts `dispatch` calls. Used both as the picker-advertised skill (only
/// the picker can reach it: it never claims) and as the aggregator stand-in.
struct Counting {
    id: &'static str,
    count: Arc<AtomicUsize>,
}

static PICKED_MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: true,
    aggregator_order: Some(0),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for Counting {
    fn id(&self) -> &'static str {
        self.id
    }
    fn manifest(&self) -> &'static SkillManifest {
        &PICKED_MANIFEST
    }
    fn description(&self) -> &'static str {
        "a counting stub used only by provider-clue routing tests"
    }
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        // Only the aggregator path calls try_dispatch on the fallthrough.
        if self.id != "llm-fallthrough" {
            return None;
        }
        Some(self.dispatch(_ctx, _utt, Claim::empty()).await)
    }
    async fn dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        self.count.fetch_add(1, Ordering::SeqCst);
        Ok(SkillOutcome {
            reply_text: None,
            via: IntentVia::Regex,
            tool: Some(self.id.to_string()),
            result: json!({ "skill": self.id }),
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: None,
            follow_up: None,
        })
    }
}

struct Harness {
    router: SkillRouter,
    ollama: MockServer,
    picked: Arc<AtomicUsize>,
    aggregator: Arc<AtomicUsize>,
}

impl Harness {
    async fn picker_calls(&self) -> usize {
        self.ollama.received_requests().await.unwrap_or_default().len()
    }
}

/// Router over the real BBC + Spotify skills, a picker whose LLM always
/// answers "other", and a counting aggregator.
async fn provider_router(ctx: &OrchestratorContext) -> Harness {
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "message": { "content": "other" } })),
        )
        .mount(&ollama)
        .await;
    let picked = Arc::new(AtomicUsize::new(0));
    let aggregator = Arc::new(AtomicUsize::new(0));
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.playback.clone(),
        )),
        Box::new(Counting {
            id: "other",
            count: picked.clone(),
        }),
    ];
    let advertised: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(Counting {
        id: "other",
        count: Arc::new(AtomicUsize::new(0)),
    })];
    let mut picker_cfg = PickerConfig::llm("llm-fallthrough");
    picker_cfg.voice_config.ollama_base_url = ollama.uri();
    let router = SkillRouter::new(
        skills,
        Box::new(Counting {
            id: "llm-fallthrough",
            count: aggregator.clone(),
        }),
    )
    .with_picker(&advertised, picker_cfg);
    Harness {
        router,
        ollama,
        picked,
        aggregator,
    }
}

// spec: skill-routing/on-the-bbc-clue-claims-to-bbc
#[tokio::test]
async fn on_the_bbc_clue_claims_to_bbc_with_route_path_claimed_and_no_picker() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let resolver = MockServer::start().await;
    let ctx = test_ctx(&dir, resolver.uri());
    let h = provider_router(&ctx).await;
    let utt = Utterance::text("play the archers on the bbc");

    assert!(
        BbcSkill::new().claim(&ctx, &utt).await.is_some(),
        "BbcSkill::claim must return a claim for the `on the bbc` clue"
    );

    let result = h.router.route(&ctx, utt).await;
    assert_eq!(result.route_path, RoutePath::Claimed);
    assert_eq!(result.route_path.as_str(), "claimed");
    assert_eq!(result.skill_id, "bbc");
    assert_eq!(h.picker_calls().await, 0, "picker LLM must not run on a claim");
    assert_eq!(h.picked.load(Ordering::SeqCst), 0);
    assert_eq!(h.aggregator.load(Ordering::SeqCst), 0);
}

// spec: skill-routing/utterance-containing-spotify-claim-routes-to-spotifyskill
#[tokio::test]
async fn spotify_clue_claims_to_spotify_with_route_path_claimed_and_no_picker() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let resolver = MockServer::start().await;
    let ctx = test_ctx(&dir, resolver.uri());
    let h = provider_router(&ctx).await;
    let utt = Utterance::text("play the Beatles on Spotify");

    let spotify = SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone());
    assert!(spotify.claim(&ctx, &utt).await.is_some());

    let result = h.router.route(&ctx, utt).await;
    assert_eq!(result.route_path, RoutePath::Claimed);
    // `skill_id` is what the /listen activations writer records as `skill`.
    assert_eq!(result.skill_id, "spotify");
    assert_eq!(h.picker_calls().await, 0, "picker LLM must not run on a claim");
    assert_eq!(h.picked.load(Ordering::SeqCst), 0);
    assert_eq!(h.aggregator.load(Ordering::SeqCst), 0);
}

// spec: skill-routing/utterance-containing-a-music-account-noun-claim-routes-to-spotifyskill
#[tokio::test]
async fn music_account_nouns_claim_route_to_spotify() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let resolver = MockServer::start().await;
    let ctx = test_ctx(&dir, resolver.uri());
    let h = provider_router(&ctx).await;
    let spotify = SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone());

    for text in [
        "play me a Charli XCX track",
        "play the new album by Wet Leg",
        "play some music by this artist",
        "play my running playlist",
        "play the latest podcast from Joe",
    ] {
        let utt = Utterance::text(text);
        assert!(
            spotify.claim(&ctx, &utt).await.is_some(),
            "SpotifySkill::claim must claim {text:?}"
        );
        let result = h.router.route(&ctx, utt).await;
        assert_eq!(result.route_path, RoutePath::Claimed, "{text:?}");
        assert_eq!(result.skill_id, "spotify", "{text:?}");
    }
    assert_eq!(h.picker_calls().await, 0);
}

// spec: skill-routing/utterance-not-containing-the-keyword-set-does-not-reach-spotifyskill
#[tokio::test]
async fn play_some_music_does_not_reach_spotify_and_falls_through_to_the_picker() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    // No /catalog/match mock: the 404 is a probe miss, so the turn falls
    // through to the picker.
    let resolver = MockServer::start().await;
    let ctx = test_ctx(&dir, resolver.uri());
    let h = provider_router(&ctx).await;
    let utt = Utterance::text("play some music");

    let spotify = SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone());
    assert!(spotify.claim(&ctx, &utt).await.is_none());

    let result = h.router.route(&ctx, utt).await;
    assert_eq!(result.route_path, RoutePath::PickerRouted);
    assert_eq!(result.skill_id, "other");
    assert!(h.picker_calls().await >= 1, "the picker must be consulted");
    assert_eq!(h.picked.load(Ordering::SeqCst), 1);
    // play_spotify is reachable only through SpotifySkill's dispatch or the
    // aggregator; neither ran.
    assert_ne!(result.skill_id, "spotify");
    assert_eq!(h.aggregator.load(Ordering::SeqCst), 0);
    let tool = result.result.as_ref().ok().and_then(|o| o.tool.clone());
    assert_ne!(tool.as_deref(), Some("play_spotify"));
}

// spec: skill-routing/the-vocabulary-is-exact-longer-titles-are-not-hijacked
#[tokio::test]
async fn longer_title_starting_with_a_vocabulary_phrase_is_not_claimed_and_reaches_the_probe() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let resolver = MockServer::start().await;
    let below_threshold = contract("catalog-match/directory")
        .with_field("title", json!("The News Quiz"))
        .with_field("score", json!(0.5));
    Mock::given(method("GET"))
        .and(path("/catalog/match"))
        .and(query_param("q", "the news quiz"))
        .respond_with(ResponseTemplate::new(200).set_body_json(below_threshold))
        .expect(1)
        .mount(&resolver)
        .await;
    let ctx = test_ctx(&dir, resolver.uri());
    let h = provider_router(&ctx).await;
    let bbc = BbcSkill::new();

    // The bare vocabulary phrase claims; the longer title does not.
    assert!(bbc.claim(&ctx, &Utterance::text("play the news")).await.is_some());
    let utt = Utterance::text("play the news quiz");
    assert!(
        bbc.claim(&ctx, &utt).await.is_none(),
        "the generic vocabulary must not claim a longer title"
    );

    let result = h.router.route(&ctx, utt).await;
    assert_ne!(result.route_path, RoutePath::Claimed);
    assert_eq!(result.route_path, RoutePath::PickerRouted);
    // The `.expect(1)` on the probe mock is verified when `resolver` drops;
    // assert it here too so the failure names the probe.
    let probes = resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/catalog/match")
        .count();
    assert_eq!(probes, 1, "the turn must continue to the catalog probe");
}

// spec: skill-routing/a-skill-s-before-declarations-determine-claim-precedence
#[tokio::test]
async fn before_declarations_put_playback_control_ahead_of_bbc_and_spotify() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let resolver = MockServer::start().await;
    let ctx = test_ctx(&dir, resolver.uri());

    // Registered LAST, so only its `before` declaration can move it ahead.
    let registry = SkillRegistry::builder()
        .skill(Box::new(BbcSkill::new()))
        .skill(Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.playback.clone(),
        )))
        .skill(Box::new(PlaybackControlSkill::new()))
        .build();
    let order: Vec<&str> = registry.dispatch_list().iter().map(|s| s.id()).collect();
    let pos = |id: &str| order.iter().position(|x| *x == id).unwrap();
    assert!(pos("playback-control") < pos("bbc"), "{order:?}");
    assert!(pos("playback-control") < pos("spotify"), "{order:?}");
    assert!(pos("bbc") < pos("spotify"), "registration order tiebreak: {order:?}");

    let fallthrough = Counting {
        id: "llm-fallthrough",
        count: Arc::new(AtomicUsize::new(0)),
    };
    let router = SkillRouter::new(registry.into_dispatch_list(), Box::new(fallthrough));
    let again = router.route(&ctx, Utterance::text("play it again")).await;
    assert_eq!(again.route_path, RoutePath::Claimed);
    assert_eq!(again.skill_id, "playback-control");
    let bbc_track = router
        .route(&ctx, Utterance::text("play that BBC track"))
        .await;
    assert_eq!(bbc_track.route_path, RoutePath::Claimed);
    assert_eq!(bbc_track.skill_id, "bbc");
}
