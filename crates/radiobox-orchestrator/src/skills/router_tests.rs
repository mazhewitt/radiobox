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
use crate::config::Config;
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
            reply_text: None,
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
        ..Config::test_default()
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
                ctx_for_spotify.state.playback.clone(),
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
    let current = ctx.state.playback.current_provider().await;
    assert_eq!(current, crate::spotify::Provider::Bbc);
}

#[tokio::test]
async fn current_provider_can_flip_to_spotify_and_back() {
    let ctx = test_ctx();
    ctx.state
        .playback
        .switch_provider(crate::spotify::Provider::Spotify)
        .await;
    assert_eq!(
        ctx.state.playback.current_provider().await,
        crate::spotify::Provider::Spotify
    );

    ctx.state
        .playback
        .switch_provider(crate::spotify::Provider::Bbc)
        .await;
    assert_eq!(
        ctx.state.playback.current_provider().await,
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

// spec: skill-routing/play-again-routes-to-restart-not-to-a-content-provider-replay
// spec: skill-routing/play-it-again-does-not-trigger-a-new-spotify-search
#[tokio::test]
async fn play_it_again_claims_playback_control_not_bbc_or_spotify() {
    use crate::skills::{BbcSkill, PlaybackControlSkill, SpotifySkill};
    use radiobox_voice::skill::Skill;
    let ctx = test_ctx();
    let playback = PlaybackControlSkill::new();
    let bbc = BbcSkill::new();
    let spotify = SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone());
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
// spec: skill-routing/back-to-live-claims-to-playbackcontrolskill-with-playbackaction-backtolive
#[tokio::test]
async fn back_to_live_claims_playback_control_not_bbc_or_spotify() {
    use crate::skills::{BbcSkill, PlaybackControlSkill, SpotifySkill};
    use radiobox_voice::skill::Skill;
    let ctx = test_ctx();
    let playback = PlaybackControlSkill::new();
    let bbc = BbcSkill::new();
    let spotify = SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone());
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
    let spotify = SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone());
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
    let spotify = SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone());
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

// spec: skill-routing/previous-claims-to-playbackcontrolskill-with-playbackaction-previous
// spec: skill-routing/restart-the-track-claims-to-playbackcontrolskill-with-playbackaction-restart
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
            ctx.state.playback.clone(),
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
            ctx.state.playback.clone(),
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

/// .scratch/bbc-resume-after-pause/05: the short misheard-resume shortcut in
/// playback-control is unanchored and playback-control dispatches BEFORE the
/// timer skill, so it must not steal "resume the timer" (voice-timers spec,
/// "Resume a paused timer"). The sightings themselves must still claim.
#[tokio::test]
async fn short_resume_shortcut_leaves_resume_timer_to_timer_skill() {
    let ctx = test_ctx();
    let skills: Vec<Box<dyn radiobox_voice::skill::Skill<OrchestratorContext>>> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.playback.clone(),
        )),
        Box::new(StopEverythingSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(WeatherSkill::new()),
    ];
    let (fallthrough, _) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));

    for (utterance, expected) in &[
        ("resume the timer", "timer"),
        ("resume timer", "timer"),
        ("Resume the timer.", "timer"),
        ("the job is resumed.", "playback-control"),
        ("HR was resumed.", "playback-control"),
    ] {
        let result = router.route(&ctx, Utterance::text(*utterance)).await;
        assert_eq!(
            result.skill_id, *expected,
            "'{utterance}' must route to {expected}, got: {}",
            result.skill_id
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

// spec: skill-routing/lights-utterance-is-not-stolen-by-spotify-keyword-claim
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
            ctx.state.playback.clone(),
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
            ctx.state.playback.clone(),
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

// ── Index probe at the claim→picker seam (provider-routing-index-probe §3.2) ──
//
// A tempdir-backed `Config` mirroring `bbc.rs::tests::dispatch_test_ctx`
// (dry_run: false, so `BbcSkill::dispatch` really hits the mock resolver's
// `/play`), but with the resolver URL parameterised so these tests can point
// it at a wiremock server that also serves `/catalog/match`.
mod index_probe_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use async_trait::async_trait;
    use radiobox_voice::skill::{
        IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
    };
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::{BbcSkill, OrchestratorContext, PickerConfig, RoutePath, SkillRouter};
    use crate::config::Config;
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
        let state = ServerState::new(cfg).expect("state");
        OrchestratorContext::new(state)
    }

    /// Like `test_ctx`, but with TTS enabled and pointed at a mock Piper
    /// server. `router_tests::test_ctx` (the outer module's helper) and the
    /// plain `test_ctx` above both set `tts_enabled: false`, so
    /// `confirmation::speak_for_voice` short-circuits on
    /// `state.tts_client.as_ref()?` before any confirmation string is ever
    /// built — the suite is structurally blind to bugs in what text gets
    /// spoken. This helper exists specifically so the index-probe
    /// confirmation-text regression test below can see the real string.
    fn test_ctx_with_tts(
        dir: &tempfile::TempDir,
        resolver_url: String,
        tts_url: String,
    ) -> OrchestratorContext {
        let cfg = Config {
            resolver_url,
            dry_run: false,
            tts_url,
            tts_enabled: true,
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
        let state = ServerState::new(cfg).expect("state");
        OrchestratorContext::new(state)
    }

    /// A picker-advertised stub skill (distinct from the router-level
    /// `StubSkill` above, which self-claims unconditionally via the default
    /// `claim` impl and is therefore unsuitable here — this skill must
    /// NEVER claim in phase 1, only ever run when the picker names it
    /// directly). `try_dispatch`/`claim` always return `None`; `dispatch`
    /// is overridden to always produce an outcome, matching how the router
    /// invokes a picker-routed skill (`skill.dispatch(ctx, &utt,
    /// Claim::empty())`, bypassing `claim` entirely).
    struct PickedSkill {
        id: &'static str,
        dispatch_count: Arc<AtomicUsize>,
    }

    static PICKED_MANIFEST: SkillManifest = SkillManifest {
        claims_via_regex: false,
        picker_advertised: true,
        aggregator_order: Some(0),
        before: &[],
    };

    #[async_trait]
    impl Skill<OrchestratorContext> for PickedSkill {
        fn id(&self) -> &'static str {
            self.id
        }
        fn manifest(&self) -> &'static SkillManifest {
            &PICKED_MANIFEST
        }
        fn description(&self) -> &'static str {
            "a picker-advertised stub used only by index-probe router tests"
        }
        async fn try_dispatch(
            &self,
            _ctx: &OrchestratorContext,
            _utt: &Utterance,
        ) -> Option<Result<SkillOutcome, SkillFailure>> {
            None
        }
        async fn dispatch(
            &self,
            _ctx: &OrchestratorContext,
            _utt: &Utterance,
            _claim: radiobox_voice::skill::Claim,
        ) -> Result<SkillOutcome, SkillFailure> {
            self.dispatch_count.fetch_add(1, Ordering::SeqCst);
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

    /// A fallthrough stub that records how many times it dispatched, so
    /// tests can assert it was NEVER consulted on a confident-probe turn.
    struct CountingFallthrough {
        dispatch_count: Arc<AtomicUsize>,
    }

    static FALLTHROUGH_MANIFEST: SkillManifest = SkillManifest {
        claims_via_regex: false,
        picker_advertised: false,
        aggregator_order: Some(0),
        before: &[],
    };

    #[async_trait]
    impl Skill<OrchestratorContext> for CountingFallthrough {
        fn id(&self) -> &'static str {
            "llm-fallthrough"
        }
        fn manifest(&self) -> &'static SkillManifest {
            &FALLTHROUGH_MANIFEST
        }
        async fn try_dispatch(
            &self,
            _ctx: &OrchestratorContext,
            utt: &Utterance,
        ) -> Option<Result<SkillOutcome, SkillFailure>> {
            self.dispatch_count.fetch_add(1, Ordering::SeqCst);
            Some(Ok(SkillOutcome {
                reply_text: None,
                via: IntentVia::Llm,
                tool: None,
                result: json!({ "skill": "llm-fallthrough", "captured": utt.text.clone() }),
                confirmation: None,
                activation_args: json!({}),
                attributed_skill: None,
                follow_up: None,
            }))
        }
    }

    /// Picker config pointed at a wiremock "ollama" server, so tests can
    /// assert on how many `/api/chat` requests the picker actually issued.
    fn picker_cfg(ollama_base_url: String, fallthrough_id: &'static str) -> PickerConfig {
        let mut cfg = PickerConfig::llm(fallthrough_id);
        cfg.voice_config.ollama_base_url = ollama_base_url;
        cfg
    }

    /// Confident catalog-match probe (score >= 0.9) dispatches BBC directly
    /// on the matched PID, `route_path == IndexProbed`, and — the key
    /// assertion — the picker is never consulted: the mock "ollama" server
    /// backing the picker receives zero `/api/chat` requests, and the
    /// fallthrough is never dispatched either.
    // spec: skill-routing/a-strong-catalog-match-routes-to-bbc-without-the-picker
    // spec: skill-routing/the-probe-queries-the-subject-not-the-utterance
    #[tokio::test]
    async fn confident_match_dispatches_bbc_and_skips_picker_entirely() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .and(query_param("q", "more or less"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pid": "b006qshy",
                "title": "More or Less",
                "score": 0.95
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .and(body_partial_json(
                json!({ "kind": "audio", "name": "More or Less" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "More or Less",
                "source": "tier1",
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        // A mock ollama server that WOULD answer any picker call, so a test
        // failure (the picker actually running) doesn't hang or panic —
        // the assertion is on the request count, not on the call failing.
        let ollama = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": { "content": "other" }
            })))
            .mount(&ollama)
            .await;

        let ctx = test_ctx(&dir, resolver.uri());
        let dispatch_count = Arc::new(AtomicUsize::new(0));
        let other = PickedSkill {
            id: "other",
            dispatch_count: dispatch_count.clone(),
        };
        let fallthrough_count = Arc::new(AtomicUsize::new(0));
        let fallthrough = CountingFallthrough {
            dispatch_count: fallthrough_count.clone(),
        };

        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> =
            vec![Box::new(BbcSkill::new()), Box::new(other)];
        let advertised: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(PickedSkill {
            id: "other",
            dispatch_count: Arc::new(AtomicUsize::new(0)),
        })];
        let router = SkillRouter::new(skills, Box::new(fallthrough))
            .with_picker(&advertised, picker_cfg(ollama.uri(), "llm-fallthrough"));

        let result = router
            .route(&ctx, Utterance::text("play more or less"))
            .await;

        assert_eq!(result.route_path, RoutePath::IndexProbed);
        assert_eq!(result.skill_id, "bbc");
        assert_eq!(result.picker_pick, None);
        assert_eq!(result.picker_kind, None);
        let outcome = result.result.expect("bbc dispatch should succeed");
        assert_eq!(outcome.tool.as_deref(), Some("play_audio"));

        assert_eq!(
            ollama.received_requests().await.unwrap().len(),
            0,
            "picker LLM must not be consulted on a confident probe hit"
        );
        assert_eq!(
            dispatch_count.load(Ordering::SeqCst),
            0,
            "picker-advertised skill must not run"
        );
        assert_eq!(
            fallthrough_count.load(Ordering::SeqCst),
            0,
            "aggregator fallthrough must not run"
        );
    }

    /// Critic-found regression: `ResolvedPlayable::Audio` must carry the
    /// catalog's human `title`, not `CatalogMatch.pid` — `bbc.rs`'s
    /// `play_confirmation_text` formats it verbatim into "Playing {name}"
    /// and speaks it via Piper. A PID payload would say "Playing b006qshy"
    /// out loud. Needs TTS actually enabled (`test_ctx_with_tts`) — with
    /// `tts_enabled: false` (the plain `test_ctx`/`test_ctx()` default
    /// throughout this module), `confirmation::speak_for_voice` returns
    /// `None` before the confirmation string is ever built, so the suite
    /// was structurally blind to this class of bug.
    // spec: skill-routing/a-strong-catalog-match-routes-to-bbc-without-the-picker
    #[tokio::test]
    async fn confident_match_confirmation_speaks_the_title_not_the_pid() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .and(query_param("q", "more or less"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pid": "b006qshy",
                "title": "More or Less",
                "score": 0.95
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "More or Less",
                "source": "tier1",
            })))
            .mount(&resolver)
            .await;

        let tts = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/speak"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "duration_ms": 10,
                "audio_out": "null",
                "voice": "test",
                "chars": 20
            })))
            .expect(1)
            .mount(&tts)
            .await;

        let ctx = test_ctx_with_tts(&dir, resolver.uri(), tts.uri());
        let (fallthrough, _) = super::StubSkill::fallthrough("llm-fallthrough");
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(BbcSkill::new())];
        let router = SkillRouter::new(skills, Box::new(fallthrough));

        let result = router
            .route(&ctx, Utterance::text("play more or less"))
            .await;
        assert_eq!(result.route_path, RoutePath::IndexProbed);
        assert!(result.result.is_ok(), "bbc dispatch should succeed");

        let requests = tts.received_requests().await.unwrap();
        assert_eq!(
            requests.len(),
            1,
            "Piper /speak must be called exactly once"
        );
        let body: serde_json::Value = requests[0].body_json().expect("valid JSON body");
        let spoken = body["text"].as_str().expect("text field");
        assert!(
            spoken.contains("More or Less"),
            "spoken confirmation must contain the human title, got: {spoken:?}"
        );
        assert!(
            !spoken.contains("b006qshy"),
            "spoken confirmation must NOT contain the raw PID, got: {spoken:?}"
        );
    }

    /// A match below the 0.9 threshold is discarded — the turn falls
    /// through to the picker exactly as if the probe had missed.
    // spec: skill-routing/a-below-threshold-or-no-match-probe-falls-through-to-the-picker
    #[tokio::test]
    async fn match_below_threshold_falls_through_to_picker() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .and(query_param("q", "the archers"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pid": "b006qpgr",
                "title": "The Archers",
                "score": 0.5
            })))
            .mount(&resolver)
            .await;

        let ollama = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": { "content": "other" }
            })))
            .expect(1)
            .mount(&ollama)
            .await;

        let ctx = test_ctx(&dir, resolver.uri());
        let dispatch_count = Arc::new(AtomicUsize::new(0));
        let other = PickedSkill {
            id: "other",
            dispatch_count: dispatch_count.clone(),
        };
        let fallthrough_count = Arc::new(AtomicUsize::new(0));
        let fallthrough = CountingFallthrough {
            dispatch_count: fallthrough_count.clone(),
        };
        let advertised: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(PickedSkill {
            id: "other",
            dispatch_count: Arc::new(AtomicUsize::new(0)),
        })];
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> =
            vec![Box::new(BbcSkill::new()), Box::new(other)];
        let router = SkillRouter::new(skills, Box::new(fallthrough))
            .with_picker(&advertised, picker_cfg(ollama.uri(), "llm-fallthrough"));

        let result = router
            .route(&ctx, Utterance::text("play the archers"))
            .await;

        assert_eq!(result.route_path, RoutePath::PickerRouted);
        assert_eq!(result.skill_id, "other");
        assert_eq!(dispatch_count.load(Ordering::SeqCst), 1);
        assert_eq!(fallthrough_count.load(Ordering::SeqCst), 0);
    }

    /// `None` (resolver miss, or resolver unreachable) also falls through
    /// to the picker exactly as today.
    // spec: skill-routing/a-below-threshold-or-no-match-probe-falls-through-to-the-picker
    // spec: skill-routing/probe-failure-falls-through-to-the-picker
    #[tokio::test]
    async fn probe_miss_falls_through_to_picker() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(200).set_body_string("null"))
            .mount(&resolver)
            .await;

        let ollama = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": { "content": "other" }
            })))
            .expect(1)
            .mount(&ollama)
            .await;

        let ctx = test_ctx(&dir, resolver.uri());
        let dispatch_count = Arc::new(AtomicUsize::new(0));
        let other = PickedSkill {
            id: "other",
            dispatch_count: dispatch_count.clone(),
        };
        let (fallthrough, _) = super::StubSkill::fallthrough("llm-fallthrough");
        let advertised: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(PickedSkill {
            id: "other",
            dispatch_count: Arc::new(AtomicUsize::new(0)),
        })];
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> =
            vec![Box::new(BbcSkill::new()), Box::new(other)];
        let router = SkillRouter::new(skills, Box::new(fallthrough))
            .with_picker(&advertised, picker_cfg(ollama.uri(), "llm-fallthrough"));

        let result = router
            .route(&ctx, Utterance::text("play the archers"))
            .await;

        assert_eq!(result.route_path, RoutePath::PickerRouted);
        assert_eq!(result.skill_id, "other");
        assert_eq!(dispatch_count.load(Ordering::SeqCst), 1);
    }

    /// A claim-phase hit ("play radio 4" — BBC's own closed-vocab regex)
    /// wins outright; the probe is never even issued.
    #[tokio::test]
    async fn claim_phase_hit_never_reaches_the_probe() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pid": "should-not-be-used",
                "title": "should not be used",
                "score": 1.0
            })))
            .expect(0)
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "BBC Radio 4",
                "source": "tier2",
            })))
            .mount(&resolver)
            .await;

        let ctx = test_ctx(&dir, resolver.uri());
        let (fallthrough, _) = super::StubSkill::fallthrough("llm-fallthrough");
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(BbcSkill::new())];
        let router = SkillRouter::new(skills, Box::new(fallthrough));

        let result = router.route(&ctx, Utterance::text("play radio 4")).await;

        assert_eq!(result.route_path, RoutePath::Claimed);
        assert_eq!(result.skill_id, "bbc");
    }

    /// A non-play utterance never issues a probe call at all — zero
    /// requests against the mock `/catalog/match` endpoint.
    // spec: skill-routing/the-probe-runs-only-on-play-shaped-utterances
    #[tokio::test]
    async fn non_play_utterance_never_probes() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(200).set_body_string("null"))
            .expect(0)
            .mount(&resolver)
            .await;

        let ctx = test_ctx(&dir, resolver.uri());
        let (fallthrough, fallthrough_probe) = super::StubSkill::fallthrough("llm-fallthrough");
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(BbcSkill::new())];
        let router = SkillRouter::new(skills, Box::new(fallthrough));

        let result = router
            .route(&ctx, Utterance::text("what's the weather"))
            .await;

        assert_eq!(result.route_path, RoutePath::AggregatorFallthrough);
        assert_eq!(fallthrough_probe.dispatches(), 1);
    }

    /// With no picker configured at all, a probe miss still falls through
    /// to the aggregator exactly as today.
    // spec: skill-routing/a-below-threshold-or-no-match-probe-falls-through-to-the-picker
    #[tokio::test]
    async fn probe_miss_with_no_picker_falls_through_to_aggregator() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(200).set_body_string("null"))
            .mount(&resolver)
            .await;

        let ctx = test_ctx(&dir, resolver.uri());
        let (fallthrough, fallthrough_probe) = super::StubSkill::fallthrough("llm-fallthrough");
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(BbcSkill::new())];
        let router = SkillRouter::new(skills, Box::new(fallthrough));

        let result = router
            .route(&ctx, Utterance::text("play the archers"))
            .await;

        assert_eq!(result.route_path, RoutePath::AggregatorFallthrough);
        assert_eq!(result.skill_id, "llm-fallthrough");
        assert_eq!(fallthrough_probe.dispatches(), 1);
    }

    // ── search-improvements/11 unit 2 ───────────────────────────────────

    /// A router over the real `BbcSkill` plus a picker whose LLM answers
    /// "other", so a turn that reaches the picker is `PickerRouted` to the
    /// counting `other` skill. Returns the router, the ollama mock (for
    /// request counts) and the picker-dispatch counter.
    async fn bbc_router_with_counting_picker() -> (SkillRouter, MockServer, Arc<AtomicUsize>) {
        let ollama = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": { "content": "other" }
            })))
            .mount(&ollama)
            .await;
        let dispatch_count = Arc::new(AtomicUsize::new(0));
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
            Box::new(BbcSkill::new()),
            Box::new(PickedSkill {
                id: "other",
                dispatch_count: dispatch_count.clone(),
            }),
        ];
        let advertised: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(PickedSkill {
            id: "other",
            dispatch_count: Arc::new(AtomicUsize::new(0)),
        })];
        let fallthrough = CountingFallthrough {
            dispatch_count: Arc::new(AtomicUsize::new(0)),
        };
        let router = SkillRouter::new(skills, Box::new(fallthrough))
            .with_picker(&advertised, picker_cfg(ollama.uri(), "llm-fallthrough"));
        (router, ollama, dispatch_count)
    }

    /// A programmes-index hit (the widened probe corpus) routes exactly like a
    /// directory hit: BBC `Audio { name: <title> }`, `IndexProbed`, no picker.
    #[tokio::test]
    async fn programmes_index_hit_dispatches_bbc_audio_and_skips_picker() {
        use crate::resolve::contracts::contract;

        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .and(query_param("q", "the world at one"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(contract("catalog-match/programmes-index")),
            )
            .expect(1)
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .and(body_partial_json(json!({ "kind": "audio", "name": "World at One" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "World at One",
                "source": "tier3",
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = test_ctx(&dir, resolver.uri());
        let (router, ollama, picked) = bbc_router_with_counting_picker().await;
        let result = router
            .route(&ctx, Utterance::text("play the world at one"))
            .await;

        assert_eq!(result.route_path, RoutePath::IndexProbed);
        assert_eq!(result.skill_id, "bbc");
        assert_eq!(ollama.received_requests().await.unwrap().len(), 0);
        assert_eq!(picked.load(Ordering::SeqCst), 0);
    }

    /// Mounts a `/catalog/match` stub that WOULD route "the next episode" to
    /// the real programme "The Next Episode" (p0781wkb) at 1.0, and expects it
    /// is never called.
    async fn next_episode_probe_stub() -> MockServer {
        use crate::resolve::contracts::{contract, ContractExt};
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    contract("catalog-match/programmes-index")
                        .with_field("pid", json!("p0781wkb"))
                        .with_field("title", json!("The Next Episode")),
                ),
            )
            .expect(0)
            .mount(&resolver)
            .await;
        resolver
    }

    async fn assert_bare_stepping_phrase_never_probes(ctx: &OrchestratorContext, resolver: &MockServer) {
        assert_stepping_utterance_never_probes(ctx, resolver, "play the next episode").await;
    }

    async fn assert_stepping_utterance_never_probes(
        ctx: &OrchestratorContext,
        resolver: &MockServer,
        text: &str,
    ) {
        let (router, _ollama, picked) = bbc_router_with_counting_picker().await;
        let result = router.route(ctx, Utterance::text(text)).await;

        let probes = resolver
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.url.path() == "/catalog/match")
            .count();
        assert_eq!(probes, 0, "a bare stepping phrase must never issue the catalog probe");
        assert_ne!(result.route_path, RoutePath::IndexProbed);
        // Where it goes today when BbcSkill does not claim it: the picker.
        assert_eq!(result.route_path, RoutePath::PickerRouted);
        assert_eq!(picked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn bare_stepping_phrase_skips_probe_with_nothing_remembered() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = next_episode_probe_stub().await;
        let ctx = test_ctx(&dir, resolver.uri());
        assert_bare_stepping_phrase_never_probes(&ctx, &resolver).await;
    }

    /// The guard tests the probe SUBJECT, not the utterance: STEP_PATTERNS
    /// only allow a `play` / `put on` prefix, but the probe also extracts a
    /// subject after `listen to` / `stick on`, which would otherwise hit
    /// "The Next Episode" (p0781wkb).
    #[tokio::test]
    async fn stepping_subject_after_listen_to_skips_probe() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = next_episode_probe_stub().await;
        let ctx = test_ctx(&dir, resolver.uri());
        assert_stepping_utterance_never_probes(&ctx, &resolver, "listen to the next episode").await;
    }

    #[tokio::test]
    async fn stepping_subject_after_stick_on_skips_probe() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = next_episode_probe_stub().await;
        let ctx = test_ctx(&dir, resolver.uri());
        assert_stepping_utterance_never_probes(&ctx, &resolver, "stick on the next episode").await;
    }

    // spec: episode-navigation/the-bare-phrase-is-not-claimed-while-spotify-is-current
    #[tokio::test]
    async fn bare_stepping_phrase_skips_probe_while_spotify_is_current() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = next_episode_probe_stub().await;
        let ctx = test_ctx(&dir, resolver.uri());
        ctx.state
            .playback
            .switch_provider(crate::spotify::Provider::Spotify)
            .await;
        assert_bare_stepping_phrase_never_probes(&ctx, &resolver).await;
    }

    #[tokio::test]
    async fn bare_stepping_phrase_skips_probe_while_bbc_live_is_current() {
        use crate::server::{BbcContentKind, LastBbc};
        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = next_episode_probe_stub().await;
        let ctx = test_ctx(&dir, resolver.uri());
        ctx.state
            .playback
            .switch_provider(crate::spotify::Provider::Bbc)
            .await;
        ctx.state
            .playback
            .remember_bbc(LastBbc {
                kind: BbcContentKind::Live,
                station_or_title: "bbc_radio_fourfm".to_string(),
                programme_id: None,
                episode_pid: None,
                programme_title: None,
            })
            .await;
        assert_bare_stepping_phrase_never_probes(&ctx, &resolver).await;
    }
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

// ── Courtesy pre-claim (.scratch/archive/courtesy-phrase-turns/01) ───────────────
//
// A bare courtesy phrase must terminate in the CLAIM phase — never reach
// the aggregator, which picks no tool and ends on the spoken apology.

#[tokio::test]
async fn courtesy_phrase_is_claimed_and_speaks_nothing() {
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
    let router = SkillRouter::new(
        vec![Box::new(super::CourtesySkill::new())],
        Box::new(fallthrough),
    );

    for phrase in ["thank you", "thanks", "thank you jarvis", "cheers"] {
        let route_result = router.route(&test_ctx(), Utterance::text(phrase)).await;
        assert_eq!(route_result.skill_id, "courtesy", "phrase {phrase:?}");
        assert_eq!(
            route_result.route_path,
            super::RoutePath::Claimed,
            "phrase {phrase:?} must be claimed, not routed to the aggregator"
        );
        let outcome = route_result.result.expect("ok outcome");
        assert_eq!(outcome.tool.as_deref(), Some("courtesy"));
        assert!(
            outcome.confirmation.is_none(),
            "a courtesy turn speaks nothing"
        );
        assert!(
            outcome.follow_up.is_none(),
            "a courtesy turn opens no follow-up window"
        );
    }
    assert_eq!(
        fallthrough_probe.dispatches(),
        0,
        "no courtesy phrase may reach the LLM aggregator"
    );
}

#[tokio::test]
async fn courtesy_prefix_on_a_real_command_routes_normally() {
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
    let router = SkillRouter::new(
        vec![Box::new(super::CourtesySkill::new())],
        Box::new(fallthrough),
    );

    let route_result = router
        .route(&test_ctx(), Utterance::text("thank you, play radio 4"))
        .await;
    assert_eq!(
        route_result.route_path,
        super::RoutePath::AggregatorFallthrough,
        "an utterance longer than the courtesy phrase is a normal command"
    );
    assert_eq!(route_result.skill_id, "bbc");
    assert_eq!(fallthrough_probe.dispatches(), 1);
}

// skill-routing "Help tool joins the aggregator union without stealing
// action turns": with the help skill registered exactly as server.rs does
// (catalog built from the skills registered before it, help appended
// last), claimed utterances route exactly as without it, and the
// aggregator fallthrough is never consulted.

// spec: skill-routing/claimed-routes-are-unaffected-by-the-help-fragment
#[tokio::test]
async fn claimed_routes_are_unaffected_by_the_help_fragment() {
    use radiobox_voice::skill::Skill as _;

    let ctx = test_ctx();
    let production_skills = |ctx: &OrchestratorContext| -> Vec<super::BoxedSkill> {
        vec![
            Box::new(super::CourtesySkill::new()),
            Box::new(NowPlayingSkill::new()),
            Box::new(PlaybackControlSkill::new()),
            Box::new(BbcSkill::new()),
            Box::new(SpotifySkill::new(
                ctx.state.spotify_client.clone(),
                ctx.state.playback.clone(),
            )),
            Box::new(StopEverythingSkill::new()),
            Box::new(TimerSkill::new()),
        ]
    };

    let (without_ft, without_probe) = StubSkill::fallthrough("llm-fallthrough");
    let without_help = SkillRouter::new(production_skills(&ctx), Box::new(without_ft));

    let mut with_skills = production_skills(&ctx);
    let catalog = Arc::new(super::HelpCatalog::from_skills(&with_skills));
    with_skills.push(Box::new(super::HelpSkill::new(catalog)));
    assert!(
        with_skills.iter().any(|s| s.id() == "help"),
        "the help skill must be registered"
    );
    let (with_ft, with_probe) = StubSkill::fallthrough("llm-fallthrough");
    let with_help = SkillRouter::new(with_skills, Box::new(with_ft));

    for (utterance, claiming) in [
        ("back to live", "playback-control"),
        ("play the Beatles on Spotify", "spotify"),
    ] {
        let before = without_help.route(&ctx, Utterance::text(utterance)).await;
        let after = with_help.route(&ctx, Utterance::text(utterance)).await;

        assert_eq!(before.skill_id, claiming, "'{utterance}' baseline");
        assert_eq!(after.skill_id, claiming, "'{utterance}' with help");
        assert_eq!(before.route_path, super::RoutePath::Claimed);
        assert_eq!(after.route_path, super::RoutePath::Claimed);
        assert!(after.picker_pick.is_none());
        match (&before.result, &after.result) {
            (Ok(b), Ok(a)) => {
                assert_eq!(a.tool, b.tool, "'{utterance}' tool");
                assert_eq!(a.result, b.result, "'{utterance}' result");
            }
            (Err(b), Err(a)) => {
                assert_eq!(format!("{a:?}"), format!("{b:?}"), "'{utterance}' failure");
            }
            _ => panic!("'{utterance}' dispatch differs with help registered"),
        }
    }
    assert_eq!(without_probe.dispatches(), 0);
    assert_eq!(
        with_probe.dispatches(),
        0,
        "the aggregator (and so the help tool) must never be consulted"
    );
}

// ── skill-routing claim-order spies ─────────────────────────────────────
//
// `CallSpy` wraps a real skill and counts every claim / dispatch /
// try_dispatch the router makes on it, so a test can prove a later skill
// was never asked once an earlier one claimed.

struct CallSpy {
    inner: super::BoxedSkill,
    calls: Arc<AtomicUsize>,
}

impl CallSpy {
    fn wrap(inner: super::BoxedSkill) -> (Self, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                inner,
                calls: calls.clone(),
            },
            calls,
        )
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for CallSpy {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn manifest(&self) -> &'static SkillManifest {
        self.inner.manifest()
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.try_dispatch(ctx, utt).await
    }

    async fn claim(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<radiobox_voice::skill::Claim> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.claim(ctx, utt).await
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        claim: radiobox_voice::skill::Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.dispatch(ctx, utt, claim).await
    }
}

// spec: skill-routing/bbc-keyword-beats-spotify-music-account-noun
#[tokio::test]
async fn bbc_keyword_claim_means_spotify_claim_is_never_asked() {
    let ctx = test_ctx();
    let (spotify, spotify_calls) = CallSpy::wrap(Box::new(SpotifySkill::new(
        ctx.state.spotify_client.clone(),
        ctx.state.playback.clone(),
    )));
    let skills: Vec<super::BoxedSkill> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(spotify),
    ];
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));

    let result = router
        .route(&ctx, Utterance::text("play that BBC track about climate"))
        .await;

    assert_eq!(result.skill_id, "bbc");
    assert_eq!(result.route_path, super::RoutePath::Claimed);
    assert_eq!(
        spotify_calls.load(Ordering::SeqCst),
        0,
        "SpotifySkill must never be asked once BBC has claimed"
    );
    assert_eq!(fallthrough_probe.dispatches(), 0);
}

// spec: skill-routing/back-to-live-does-not-trigger-a-bbc-live-station-claim
#[tokio::test]
async fn back_to_live_on_radio_4_never_invokes_the_bbc_skill() {
    use crate::server::{BbcContentKind, LastBbc};
    use radiobox_voice::{PlaybackAction, ResolvedPlayable};

    let ctx = test_ctx();
    ctx.state
        .playback
        .switch_provider(crate::spotify::Provider::Bbc)
        .await;
    ctx.state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::Live,
            station_or_title: "bbc_radio_fourfm".to_string(),
            programme_id: None,
            episode_pid: None,
            programme_title: None,
        })
        .await;

    let claim = PlaybackControlSkill::new()
        .claim(&ctx, &Utterance::text("back to live"))
        .await
        .expect("PlaybackControlSkill must claim 'back to live'");
    let resolved = claim
        .stored_resolved
        .map(|r| r.playable)
        .or_else(|| {
            claim
                .stored_result
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .and_then(|o| o.result.get("action").cloned())
                .filter(|a| a == "back_to_live")
                .map(|_| ResolvedPlayable::Playback(PlaybackAction::BackToLive))
        });
    assert!(
        matches!(
            resolved,
            Some(ResolvedPlayable::Playback(PlaybackAction::BackToLive))
        ),
        "the claim must carry PlaybackAction::BackToLive, got {resolved:?}"
    );

    let (bbc, bbc_calls) = CallSpy::wrap(Box::new(BbcSkill::new()));
    let skills: Vec<super::BoxedSkill> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(bbc),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.playback.clone(),
        )),
    ];
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));

    let result = router.route(&ctx, Utterance::text("back to live")).await;

    assert_eq!(result.skill_id, "playback-control");
    assert_eq!(result.route_path, super::RoutePath::Claimed);
    assert_eq!(
        bbc_calls.load(Ordering::SeqCst),
        0,
        "BbcSkill must not be invoked for 'back to live'"
    );
    assert_eq!(fallthrough_probe.dispatches(), 0);
}

// spec: skill-routing/missing-zone-does-not-claim
#[tokio::test]
async fn lights_utterance_without_a_zone_is_not_claimed_and_falls_through() {
    use crate::skills::control_lights::runtime::LightsRuntime;
    use crate::skills::control_lights::{
        ControlLightsSkill, DeviceError, LightCommand, LightZone, ZoneOutcome,
    };

    struct KitchenZone {
        sets: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl LightZone for KitchenZone {
        fn name(&self) -> &str {
            "kitchen"
        }
        async fn set(&self, _cmd: LightCommand) -> ZoneOutcome {
            self.sets.fetch_add(1, Ordering::SeqCst);
            ZoneOutcome::Ok {
                partial_failures: Vec::<DeviceError>::new(),
            }
        }
    }
    let sets = Arc::new(AtomicUsize::new(0));
    let runtime = Arc::new(
        LightsRuntime::build(vec![(
            vec!["kitchen".to_string(), "the kitchen".to_string()],
            Arc::new(KitchenZone { sets: sets.clone() }) as Arc<dyn LightZone>,
        )])
        .expect("runtime with one zone"),
    );

    let ctx = test_ctx();
    let utt = Utterance::text("turn off the lights");
    assert!(
        ControlLightsSkill::new(runtime.clone())
            .claim(&ctx, &utt)
            .await
            .is_none(),
        "ControlLightsSkill must not claim a lights command with no zone"
    );

    let skills: Vec<super::BoxedSkill> = vec![
        Box::new(NowPlayingSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(ControlLightsSkill::new(runtime)),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.playback.clone(),
        )),
        Box::new(StopEverythingSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(WeatherSkill::new()),
    ];
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("llm-fallthrough");
    let router = SkillRouter::new(skills, Box::new(fallthrough));

    let result = router.route(&ctx, utt).await;

    assert_eq!(result.skill_id, "llm-fallthrough");
    assert_eq!(result.route_path, super::RoutePath::AggregatorFallthrough);
    assert_eq!(fallthrough_probe.dispatches(), 1);
    assert_eq!(sets.load(Ordering::SeqCst), 0, "no light may be actuated");
}
