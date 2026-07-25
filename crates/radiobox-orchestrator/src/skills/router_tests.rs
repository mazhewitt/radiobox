//! Router invariants — these tests run with stub skills so they exercise
//! the router alone, independent of any real intent surface.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use serde_json::json;

use super::{
    BbcSkill, Channel, MathsSkill, NowPlayingSkill, OrchestratorContext, PlaybackControlSkill,
    ShoppingListSkill, SkillRouter, SpotifySkill, StopEverythingSkill, TimerSkill, WaReplyTarget,
    WeatherSkill,
};
use crate::config::{AsrFallback, Config};
use crate::server::ServerState;

/// A test skill that matches utterances containing `needle` and records
/// whether `try_dispatch` produced an outcome.
struct StubSkill {
    id: &'static str,
    needle: &'static str,
    /// When true, this skill is the fallthrough — it produces an outcome
    /// even when the needle doesn't match (mirroring `BbcSkill`'s LLM
    /// path).
    fallthrough: bool,
    dispatch_count: Arc<AtomicUsize>,
    last_captured: Arc<std::sync::Mutex<Option<String>>>,
}

impl StubSkill {
    fn new(id: &'static str, needle: &'static str) -> (Self, Probe) {
        Self::with_role(id, needle, false)
    }

    fn fallthrough(id: &'static str) -> (Self, Probe) {
        Self::with_role(id, "__never__", true)
    }

    fn with_role(id: &'static str, needle: &'static str, fallthrough: bool) -> (Self, Probe) {
        let dispatch_count = Arc::new(AtomicUsize::new(0));
        let last_captured = Arc::new(std::sync::Mutex::new(None));
        let skill = Self {
            id,
            needle,
            fallthrough,
            dispatch_count: dispatch_count.clone(),
            last_captured: last_captured.clone(),
        };
        let probe = Probe {
            dispatch_count,
            last_captured,
        };
        (skill, probe)
    }
}

#[derive(Clone)]
struct Probe {
    dispatch_count: Arc<AtomicUsize>,
    last_captured: Arc<std::sync::Mutex<Option<String>>>,
}

impl Probe {
    fn dispatches(&self) -> usize {
        self.dispatch_count.load(Ordering::SeqCst)
    }

    fn last_captured(&self) -> Option<String> {
        self.last_captured.lock().unwrap().clone()
    }
}

static STUB_MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: Some(0),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for StubSkill {
    fn id(&self) -> &'static str {
        self.id
    }

    fn manifest(&self) -> &'static SkillManifest {
        &STUB_MANIFEST
    }

    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let needle_hit = utt.text.contains(self.needle);
        let captured = if needle_hit {
            self.needle.to_string()
        } else if self.fallthrough {
            format!("fallthrough:{}", utt.text)
        } else {
            return None;
        };

        self.dispatch_count.fetch_add(1, Ordering::SeqCst);
        *self.last_captured.lock().unwrap() = Some(captured.clone());

        let id = self.id;
        Some(Ok(SkillOutcome {
            via: IntentVia::Regex,
            tool: Some(id.to_string()),
            result: json!({ "skill": id, "captured": captured }),
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: None,
            follow_up: None,
        }))
    }
}

fn test_ctx() -> OrchestratorContext {
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: true,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::env::temp_dir().join(format!(
            "radiobox-router-test-{}.json",
            uuid::Uuid::new_v4()
        )),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-router-test-act-{}", uuid::Uuid::new_v4())),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-router-test-prefs-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: crate::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
    };
    OrchestratorContext::new(ServerState::new(cfg).unwrap())
}

/// §4.3 of `router-cleanup-and-classifier-picker`: a router with no
/// picker attached must report `picker_kind = None` on claim-routed and
/// aggregator-fallthrough turns. (The classifier/hybrid/LLM picker_kind
/// values are exercised via the matrix harness and the picker module's
/// own unit tests; their plumbing here is the same code path.)
#[tokio::test]
async fn route_without_picker_reports_picker_kind_none() {
    let (early, _) = StubSkill::new("early", "radio");
    let (fallthrough, _) = StubSkill::fallthrough("bbc");
    let router = SkillRouter::new(vec![Box::new(early)], Box::new(fallthrough));

    // Claimed path.
    let claimed = router
        .route(&test_ctx(), Utterance::text("play radio 4"))
        .await;
    assert_eq!(claimed.route_path, super::RoutePath::Claimed);
    assert_eq!(claimed.picker_kind, None);

    // Aggregator-fallthrough path (no picker attached).
    let fallthrough = router
        .route(&test_ctx(), Utterance::text("play the archers"))
        .await;
    assert_eq!(
        fallthrough.route_path,
        super::RoutePath::AggregatorFallthrough
    );
    assert_eq!(fallthrough.picker_kind, None);
}

#[tokio::test]
async fn earlier_skill_shadows_later() {
    let (early, early_probe) = StubSkill::new("early", "radio");
    let (late, late_probe) = StubSkill::new("late", "radio");
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
    let router = SkillRouter::new(vec![Box::new(early), Box::new(late)], Box::new(fallthrough));

    let route_result = router
        .route(&test_ctx(), Utterance::text("play radio 4"))
        .await;
    let skill_id = route_result.skill_id;
    let outcome = route_result.result.expect("ok outcome");

    assert_eq!(skill_id, "early");
    assert_eq!(route_result.route_path, super::RoutePath::Claimed);
    assert_eq!(outcome.result["skill"], "early");
    assert_eq!(early_probe.dispatches(), 1);
    assert_eq!(late_probe.dispatches(), 0, "later skill must not run");
    assert_eq!(fallthrough_probe.dispatches(), 0);
}

#[tokio::test]
async fn no_match_falls_through() {
    let (a, a_probe) = StubSkill::new("a", "timer");
    let (b, b_probe) = StubSkill::new("b", "pause");
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
    let router = SkillRouter::new(vec![Box::new(a), Box::new(b)], Box::new(fallthrough));

    let route_result = router
        .route(&test_ctx(), Utterance::text("play the archers"))
        .await;
    let skill_id = route_result.skill_id;
    let outcome = route_result.result.expect("ok outcome");

    assert_eq!(skill_id, "bbc");
    assert_eq!(
        route_result.route_path,
        super::RoutePath::AggregatorFallthrough
    );
    assert_eq!(outcome.result["skill"], "bbc");
    assert_eq!(a_probe.dispatches(), 0);
    assert_eq!(b_probe.dispatches(), 0);
    assert_eq!(fallthrough_probe.dispatches(), 1);
    assert_eq!(
        fallthrough_probe.last_captured().as_deref(),
        Some("fallthrough:play the archers")
    );
}

#[tokio::test]
async fn matched_skill_sees_its_own_utterance() {
    let (timer, timer_probe) = StubSkill::new("timer", "five minute");
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
    let router = SkillRouter::new(vec![Box::new(timer)], Box::new(fallthrough));

    let route_result = router
        .route(&test_ctx(), Utterance::text("set a five minute timer"))
        .await;
    let skill_id = route_result.skill_id;
    let outcome = route_result.result.expect("ok outcome");

    assert_eq!(skill_id, "timer");
    assert_eq!(route_result.route_path, super::RoutePath::Claimed);
    assert_eq!(outcome.result["skill"], "timer");
    assert_eq!(
        outcome.result["captured"], "five minute",
        "timer skill claimed via its own needle, not a fallthrough capture"
    );
    assert_eq!(timer_probe.dispatches(), 1);
    assert_eq!(fallthrough_probe.dispatches(), 0);
}

/// Task 1.5: assert mean `claim` wall-clock per skill per utterance is
/// under 5 milliseconds. This is the contract bound on the `claim` phase
/// from the `skill-routing` capability (no I/O, deterministic, cheap).
///
/// The corpus comes from `sounds/manifest.toml`. If the manifest is
/// absent or empty (e.g. on a fresh clone before recordings are added),
/// the test logs and exits cleanly.
#[tokio::test]
async fn claim_cost_bounded() {
    use radiobox_voice::eval;
    use std::path::PathBuf;
    use std::time::Instant;

    let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .join("sounds")
        .join("manifest.toml");

    if !manifest_path.exists() {
        eprintln!(
            "claim_cost_bounded: manifest at {} missing — skipping",
            manifest_path.display()
        );
        return;
    }

    let manifest = eval::load_manifest(&manifest_path).expect("manifest loads");
    let transcripts: Vec<String> = manifest
        .entries
        .iter()
        .filter_map(|e| e.transcript.clone())
        .collect();

    if transcripts.is_empty() {
        eprintln!("claim_cost_bounded: no transcripts in manifest — skipping");
        return;
    }

    // Production skill list (mirrors the corrected registration order in
    // server.rs: NowPlaying, PlaybackControl, BBC, Spotify, StopEverything,
    // Timer, ShoppingList, Weather, ControlLights). All skills must satisfy
    // the claim budget — including the lights skill, whose regex is a
    // three-condition AND built dynamically from a config-driven alias
    // alternation. The skill is conditionally registered in production
    // (only when `lights.yaml` has zones), so the benchmark uses a
    // single-zone stub runtime to exercise the realistic alias regex.
    let ctx_for_spotify = test_ctx();
    use crate::skills::control_lights::runtime::LightsRuntime;
    use crate::skills::control_lights::{
        ControlLightsSkill, DeviceError as LightsDeviceError, LightCommand, LightZone, ZoneOutcome,
    };
    use async_trait::async_trait;
    use std::sync::Arc;

    struct ClaimBenchZone;
    #[async_trait]
    impl LightZone for ClaimBenchZone {
        fn name(&self) -> &str {
            "kitchen"
        }
        async fn set(&self, _cmd: LightCommand) -> ZoneOutcome {
            ZoneOutcome::Ok {
                partial_failures: Vec::<LightsDeviceError>::new(),
            }
        }
    }
    let lights_runtime = Arc::new(
        LightsRuntime::build(vec![(
            vec!["kitchen".to_string(), "the kitchen".to_string()],
            Arc::new(ClaimBenchZone) as Arc<dyn LightZone>,
        )])
        .expect("runtime with one zone"),
    );

    let skills: Vec<(
        &'static str,
        Box<dyn radiobox_voice::skill::Skill<OrchestratorContext>>,
    )> = vec![
        ("now_playing", Box::new(NowPlayingSkill::new())),
        ("playback_control", Box::new(PlaybackControlSkill::new())),
        ("bbc", Box::new(BbcSkill::new())),
        (
            "spotify",
            Box::new(SpotifySkill::new(
                ctx_for_spotify.state.spotify_client.clone(),
                ctx_for_spotify.state.current_provider.clone(),
            )),
        ),
        ("stop_everything", Box::new(StopEverythingSkill::new())),
        ("timer", Box::new(TimerSkill::new())),
        ("shopping_list", Box::new(ShoppingListSkill::new())),
        ("weather", Box::new(WeatherSkill::new())),
        (
            "control_lights",
            Box::new(ControlLightsSkill::new(lights_runtime)),
        ),
    ];

    let ctx = test_ctx();

    // Per the skill-routing capability: mean claim wall-clock per skill
    // per utterance must be under 5 milliseconds.
    let budget_us = 5_000u128;

    for (id, skill) in &skills {
        let mut total_us = 0u128;
        for text in &transcripts {
            let utt = Utterance::text(text.clone());
            let t0 = Instant::now();
            let _ = skill.claim(&ctx, &utt).await;
            total_us += t0.elapsed().as_micros();
        }
        let mean_us = total_us / transcripts.len() as u128;
        eprintln!(
            "claim_cost_bounded: skill={id} n={} mean={}µs",
            transcripts.len(),
            mean_us
        );
        assert!(
            mean_us < budget_us,
            "skill {id} mean claim wall-clock {mean_us}µs exceeds {budget_us}µs budget"
        );
    }
}

// ── current_provider state transitions (add-spotify-playback group 5) ───
//
// The full BBC-success / Spotify-success / pause-no-flip / restart-Bbc
// matrix is exercised in the E2E smoke (group 11) because the success
// paths touch a real resolver and a real Spotify Web API. Here we cover
// the invariants of the state itself: initial value Bbc, writes are
// visible across readers, and a write does not interfere with a
// subsequent re-flip.

#[tokio::test]
async fn current_provider_initial_value_is_bbc() {
    let ctx = test_ctx();
    let current = *ctx.state.current_provider.read().await;
    assert_eq!(current, crate::spotify::Provider::Bbc);
}

#[tokio::test]
async fn current_provider_can_flip_to_spotify_and_back() {
    let ctx = test_ctx();
    {
        let mut w = ctx.state.current_provider.write().await;
        *w = crate::spotify::Provider::Spotify;
    }
    assert_eq!(
        *ctx.state.current_provider.read().await,
        crate::spotify::Provider::Spotify
    );

    {
        let mut w = ctx.state.current_provider.write().await;
        *w = crate::spotify::Provider::Bbc;
    }
    assert_eq!(
        *ctx.state.current_provider.read().await,
        crate::spotify::Provider::Bbc
    );
}

// ── PlaybackControlSkill priority over BBC/Spotify for restart/previous ──
//
// "play it again" and similar restart/previous utterances must be claimed
// by PlaybackControlSkill, not by BbcSkill or SpotifySkill, regardless of
// how their claim regexes are constructed.
//
// The structural assertion: PlaybackControlSkill's claim returns Some for
// these utterances; BbcSkill and SpotifySkill return None. This means even
// if registration order changes, the claim logic itself is correct.

#[tokio::test]
async fn play_it_again_claims_playback_control_not_bbc_or_spotify() {
    use crate::skills::{BbcSkill, PlaybackControlSkill, SpotifySkill};
    use radiobox_voice::skill::Skill;
    let ctx = test_ctx();
    let playback = PlaybackControlSkill::new();
    let bbc = BbcSkill::new();
    let spotify = SpotifySkill::new(
        ctx.state.spotify_client.clone(),
        ctx.state.current_provider.clone(),
    );
    let utt = Utterance::text("play it again");
    assert!(
        playback.claim(&ctx, &utt).await.is_some(),
        "PlaybackControlSkill must claim 'play it again'"
    );
    assert!(
        bbc.claim(&ctx, &utt).await.is_none(),
        "BbcSkill must NOT claim 'play it again'"
    );
    assert!(
        spotify.claim(&ctx, &utt).await.is_none(),
        "SpotifySkill must NOT claim 'play it again'"
    );
}

/// `back to live` (and synonyms) must be claimed by `PlaybackControlSkill`
/// ahead of `BbcSkill` / `SpotifySkill`. Covers the skill-routing spec
/// scenario "back to live does not trigger a BBC live-station claim".
#[tokio::test]
async fn back_to_live_claims_playback_control_not_bbc_or_spotify() {
    use crate::skills::{BbcSkill, PlaybackControlSkill, SpotifySkill};
    use radiobox_voice::skill::Skill;
    let ctx = test_ctx();
    let playback = PlaybackControlSkill::new();
    let bbc = BbcSkill::new();
    let spotify = SpotifySkill::new(
        ctx.state.spotify_client.clone(),
        ctx.state.current_provider.clone(),
    );
    for utterance in &[
        "back to live",
        "go live",
        "return to live",
        "catch up",
        "catch up to live",
    ] {
        let utt = Utterance::text(*utterance);
        assert!(
            playback.claim(&ctx, &utt).await.is_some(),
            "PlaybackControlSkill must claim {utterance:?}"
        );
        assert!(
            bbc.claim(&ctx, &utt).await.is_none(),
            "BbcSkill must NOT claim {utterance:?}"
        );
        assert!(
            spotify.claim(&ctx, &utt).await.is_none(),
            "SpotifySkill must NOT claim {utterance:?}"
        );
    }
}

// ── BBC keyword precedence over Spotify (add-spotify-playback) ─────────
//
// When both BBC and the Spotify keyword set could fire, BBC wins
// because it's registered before SpotifySkill in `server.rs::skill_list`.
// These tests assert the precedence at the claim layer using real
// Skill instances (no stubs).

#[tokio::test]
async fn bbc_keyword_beats_spotify_keyword() {
    use crate::skills::{BbcSkill, SpotifySkill};
    use radiobox_voice::skill::Skill;
    let ctx = test_ctx();
    let bbc = BbcSkill::new();
    let spotify = SpotifySkill::new(
        ctx.state.spotify_client.clone(),
        ctx.state.current_provider.clone(),
    );
    let utt = Utterance::text("play that BBC track about climate".to_string());
    assert!(
        bbc.claim(&ctx, &utt).await.is_some(),
        "BBC should claim (\\bbbc\\b is present)"
    );
    // Independent of registration order: SpotifySkill's claim regex
    // also matches (because `track` is in the keyword set). The
    // router's registration order is what actually picks BBC — we
    // just assert both regexes fire so the precedence is necessary,
    // not coincidence.
    assert!(
        spotify.claim(&ctx, &utt).await.is_some(),
        "SpotifySkill also matches `track`; registration order is what arbitrates"
    );
}

#[tokio::test]
async fn spotify_keyword_alone_routes_to_spotify() {
    use crate::skills::{BbcSkill, SpotifySkill};
    use radiobox_voice::skill::Skill;
    let ctx = test_ctx();
    let bbc = BbcSkill::new();
    let spotify = SpotifySkill::new(
        ctx.state.spotify_client.clone(),
        ctx.state.current_provider.clone(),
    );
    let utt = Utterance::text("play me a Charli XCX track".to_string());
    assert!(
        bbc.claim(&ctx, &utt).await.is_none(),
        "BBC should NOT claim (no \\bbbc\\b, no station phrasing)"
    );
    assert!(
        spotify.claim(&ctx, &utt).await.is_some(),
        "Spotify claims on `track`"
    );
}

// ── PlaybackControlSkill router-level precedence over BBC + Spotify ────────
//
// "restart the track" and "previous track" contain the word `track` which is
// in SpotifySkill's keyword set. With the corrected registration order
// (PlaybackControl before BBC/Spotify), these must route to playback-control.
// This test builds a production-mirror SkillRouter to assert the end-to-end
// routing, not just individual claim() calls.

#[tokio::test]
async fn playback_control_routes_before_spotify_in_production_order() {
    let ctx = test_ctx();

    // Production order (corrected): NowPlaying, PlaybackControl, BBC, Spotify, …
    let skills: Vec<Box<dyn radiobox_voice::skill::Skill<OrchestratorContext>>> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.current_provider.clone(),
        )),
        Box::new(StopEverythingSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(WeatherSkill::new()),
    ];

    let (fallthrough, _) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));

    for utterance in &["restart the track", "previous track", "play it again"] {
        let result = router.route(&ctx, Utterance::text(*utterance)).await;
        assert_eq!(
            result.skill_id, "playback-control",
            "'{utterance}' must route to playback-control, got: {}",
            result.skill_id
        );
        assert_eq!(
            result.route_path,
            super::RoutePath::Claimed,
            "'{utterance}' must be Claimed, not fallthrough"
        );
    }
}

/// `provider-named-resume`: "resume spotify" / "resume the bbc" must route to
/// playback-control through the real router, NOT to SpotifySkill (whose
/// `\bspotify\b` keyword would otherwise claim "resume spotify" and *play* a
/// search result). End-to-end guard, not just an isolated `claim()` call.
#[tokio::test]
async fn provider_named_resume_routes_to_playback_control_not_spotify() {
    let ctx = test_ctx();

    // Production order (mirrors server.rs): NowPlaying, PlaybackControl, BBC,
    // Spotify, …
    let skills: Vec<Box<dyn radiobox_voice::skill::Skill<OrchestratorContext>>> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.current_provider.clone(),
        )),
        Box::new(StopEverythingSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(WeatherSkill::new()),
    ];
    let (fallthrough, _) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));

    for utterance in &[
        "resume spotify",
        "resume the bbc",
        "resume bbc",
        "resume the radio",
        "resume radio",
        "jarvis resume spotify",
    ] {
        let result = router.route(&ctx, Utterance::text(*utterance)).await;
        assert_eq!(
            result.skill_id, "playback-control",
            "'{utterance}' must route to playback-control, got: {}",
            result.skill_id
        );
        assert_eq!(
            result.route_path,
            super::RoutePath::Claimed,
            "'{utterance}' must be Claimed, not fallthrough"
        );
    }
}

// ── ControlLightsSkill precedence over Spotify ─────────────────────────────
//
// "kitchen lights on" must route to control_lights even though SpotifySkill's
// extended-keyword regex would also fire on any utterance containing `track`,
// `album`, etc. The lights skill's `before: ["bbc", "spotify"]` constraint
// in its manifest pushes it earlier in the dispatch order; this test pins
// the end-to-end behaviour through the real `SkillRouter`.

#[tokio::test]
async fn lights_utterance_routes_to_control_lights_not_spotify() {
    use crate::skills::control_lights::runtime::LightsRuntime;
    use crate::skills::control_lights::{
        ControlLightsSkill, DeviceError, LightCommand, LightZone, ZoneOutcome,
    };
    use async_trait::async_trait;
    use std::sync::Arc;

    let ctx = test_ctx();

    // Stub backend so the test doesn't issue real HTTP.
    struct StubZone;
    #[async_trait]
    impl LightZone for StubZone {
        fn name(&self) -> &str {
            "kitchen"
        }
        async fn set(&self, _cmd: LightCommand) -> ZoneOutcome {
            ZoneOutcome::Ok {
                partial_failures: Vec::<DeviceError>::new(),
            }
        }
    }
    let runtime = Arc::new(
        LightsRuntime::build(vec![(
            vec!["kitchen".to_string(), "the kitchen".to_string()],
            Arc::new(StubZone) as Arc<dyn LightZone>,
        )])
        .expect("runtime with one zone"),
    );

    // Production order: ControlLights is registered with `before:
    // ["bbc", "spotify"]`, so by the SkillRegistry's topo sort it ends
    // up earlier than both. Here we register it BEFORE BBC and Spotify
    // explicitly to mirror what the registry would do.
    let skills: Vec<Box<dyn radiobox_voice::skill::Skill<OrchestratorContext>>> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(ControlLightsSkill::new(runtime)),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.current_provider.clone(),
        )),
    ];
    let (fallthrough, _) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));

    for utt in [
        "turn the kitchen lights on",
        "kitchen lights off",
        "the kitchen lights on",
    ] {
        let result = router.route(&ctx, Utterance::text(utt)).await;
        assert_eq!(
            result.skill_id, "control_lights",
            "'{utt}' must route to control_lights, got: {}",
            result.skill_id
        );
        assert_eq!(result.route_path, super::RoutePath::Claimed);
    }
}

/// When no zones are configured (the default for hosts without
/// lighting hardware), `ControlLightsSkill` is NOT registered and
/// lights utterances fall through to the aggregator. This pins the
/// graceful-degrade behaviour.
#[tokio::test]
async fn lights_utterance_falls_through_when_skill_unregistered() {
    let ctx = test_ctx();
    let skills: Vec<Box<dyn radiobox_voice::skill::Skill<OrchestratorContext>>> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.current_provider.clone(),
        )),
    ];
    let (fallthrough, _) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));
    let result = router
        .route(&ctx, Utterance::text("turn the kitchen lights on"))
        .await;
    assert_eq!(
        result.skill_id, "llm-fallthrough",
        "without ControlLightsSkill the lights utterance must fall through"
    );
}

/// Picker-advertised skills must override `description()` to a non-default
/// string (i.e. not equal to `id()`). The default `description()` returns
/// `id()`, so a non-overridden default signals a skill that forgot to wire
/// its scoped dispatch path.
///
/// This test covers the production picker-advertised set including MathsSkill.
#[test]
fn picker_advertised_set_has_non_default_descriptions() {
    use radiobox_voice::skill::Skill;
    let ctx = test_ctx();
    let skills: Vec<(&str, Box<dyn Skill<OrchestratorContext>>)> = vec![
        ("weather", Box::new(WeatherSkill::new())),
        ("bbc", Box::new(BbcSkill::new())),
        ("timer", Box::new(TimerSkill::new())),
        ("shopping-list", Box::new(ShoppingListSkill::new())),
        ("maths", Box::new(MathsSkill::new())),
    ];
    for (id, skill) in &skills {
        assert_ne!(
            skill.description(),
            skill.id(),
            "picker-advertised skill `{id}` must override description()"
        );
    }
    let _ = ctx;
}

/// The `maths` skill must appear in the picker-advertised set.
#[test]
fn picker_advertised_set_includes_maths() {
    use radiobox_voice::skill::Skill;
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(WeatherSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(MathsSkill::new()),
    ];
    let ids: Vec<&str> = skills.iter().map(|s| s.id()).collect();
    assert!(ids.contains(&"weather"), "weather must be advertised");
    assert!(ids.contains(&"bbc"), "bbc must be advertised");
    assert!(ids.contains(&"timer"), "timer must be advertised");
    assert!(
        ids.contains(&"shopping-list"),
        "shopping-list must be advertised"
    );
    assert!(ids.contains(&"maths"), "maths must be advertised");
}

/// `MathsSkill::description()` must contain the key phrases used in the
/// picker prompt so the LLM can route maths-shaped utterances correctly.
#[test]
fn maths_skill_description_contains_expected_text() {
    let skill = MathsSkill::new();
    let desc = skill.description();
    assert!(
        desc.contains("maths") || desc.contains("arithmetic") || desc.contains("conversion"),
        "MathsSkill description must reference arithmetic or conversions, got: {desc:?}"
    );
    assert_eq!(
        desc, "quick arithmetic and unit conversions (calculate, convert)",
        "MathsSkill description must match the picker-prompt string exactly"
    );
}

/// Channel discriminator on `OrchestratorContext` (weather-skill-followups §2):
/// the three turn entry points must produce contexts with distinct channels,
/// and the default (no explicit channel) must be `Voice` so existing call
/// sites and tests stay terse.
#[test]
fn context_channel_defaults_to_voice_and_three_constructors_set_expected_channels() {
    let voice = test_ctx();
    assert_eq!(voice.channel, Channel::Voice);
    assert!(voice.wa_reply_to.is_none());

    let say = OrchestratorContext::with_channel(voice.state.clone(), Channel::Say);
    assert_eq!(say.channel, Channel::Say);
    assert!(say.wa_reply_to.is_none());

    let wa = OrchestratorContext::with_wa_reply_to(
        voice.state.clone(),
        WaReplyTarget {
            chat_jid: "test@s.whatsapp.net".to_string(),
            message_id: "msg-1".to_string(),
        },
    );
    assert_eq!(wa.channel, Channel::Whatsapp);
    assert!(wa.wa_reply_to.is_some());
}
