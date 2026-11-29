//! skill-routing: the everyday skip phrasings ("skip this song", "next track",
//! "last song", "go back a track") are claimed by `PlaybackControlSkill` via
//! regex, under Spotify and under a current BBC on-demand programme (where the
//! existing refusal still applies). "next one" / "previous episode" stay with
//! BBC stepping and Spotify search phrasings stay with Spotify.

use radiobox_voice::skill::{Claim, IntentVia, Skill, SkillFailure, SkillOutcome, Utterance};
use serde_json::json;

use super::{BbcSkill, OrchestratorContext, PlaybackControlSkill, RoutePath, SkillRouter, SpotifySkill};
use crate::config::Config;
use crate::server::{BbcContentKind, LastBbc, ServerState};
use crate::spotify::Provider;

fn test_ctx(dir: &tempfile::TempDir) -> OrchestratorContext {
    let cfg = Config {
        resolver_url: "http://127.0.0.1:9".to_string(),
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

struct Fallthrough;

static FALLTHROUGH_MANIFEST: radiobox_voice::skill::SkillManifest =
    radiobox_voice::skill::SkillManifest {
        claims_via_regex: false,
        picker_advertised: false,
        aggregator_order: Some(0),
        before: &[],
    };

#[async_trait::async_trait]
impl Skill<OrchestratorContext> for Fallthrough {
    fn id(&self) -> &'static str {
        "llm-fallthrough"
    }
    fn manifest(&self) -> &'static radiobox_voice::skill::SkillManifest {
        &FALLTHROUGH_MANIFEST
    }
    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        Some(self.dispatch(ctx, utt, Claim::empty()).await)
    }
    async fn dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        Ok(SkillOutcome {
            reply_text: None,
            via: IntentVia::Regex,
            tool: None,
            result: json!({ "skill": "llm-fallthrough" }),
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: None,
            follow_up: None,
        })
    }
}

async fn remember_more_or_less(ctx: &OrchestratorContext) {
    ctx.state.playback.switch_provider(Provider::Bbc).await;
    ctx.state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less \u{2014} Bare minimum".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m004".to_string()),
            programme_title: Some("More or Less".to_string()),
        })
        .await;
}

// Production order: PlaybackControl ahead of BBC and Spotify.
fn production_router(ctx: &OrchestratorContext) -> SkillRouter {
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(PlaybackControlSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.playback.clone(),
        )),
    ];
    SkillRouter::new(skills, Box::new(Fallthrough))
}

const NEXT_PHRASES: [&str; 9] = [
    "skip this song",
    "skip it",
    "skip this",
    "skip some",
    "next song",
    "next track",
    "skip the song please",
    "skip please",
    "skip",
];

const PREVIOUS_PHRASES: [&str; 5] = [
    "last song",
    "last track",
    "previous song",
    "go back a track",
    "go back",
];

/// Every skip phrasing paired with the action its regex must resolve to.
fn phrases_with_action() -> Vec<(&'static str, &'static str)> {
    NEXT_PHRASES
        .iter()
        .map(|t| (*t, "next"))
        .chain(PREVIOUS_PHRASES.iter().map(|t| (*t, "previous")))
        .collect()
}

// spec-pending (link on archive of skip-phrasings-claim-via-regex): skill-routing/skip-this-song-claims-next-via-regex-while-spotify-is-current
#[tokio::test]
async fn skip_phrasings_are_claimed_by_playback_control_under_spotify() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let ctx = test_ctx(&dir);
    ctx.state.playback.switch_provider(Provider::Spotify).await;
    let router = production_router(&ctx);

    for (text, _) in phrases_with_action() {
        let result = router.route(&ctx, Utterance::text(text)).await;
        assert_eq!(result.skill_id, "playback-control", "{text:?}");
        assert_eq!(result.route_path, RoutePath::Claimed, "{text:?}");
    }
}

// spec-pending (link on archive of skip-phrasings-claim-via-regex): skill-routing/next-track-claims-next-via-regex-while-a-bbc-programme-is-current-and-is-refused
// spec-pending (link on archive of skip-phrasings-claim-via-regex): skill-routing/last-song-and-go-back-a-track-claim-previous-via-regex
#[tokio::test]
async fn skip_phrasings_under_bbc_on_demand_are_claimed_and_refused() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let ctx = test_ctx(&dir);
    remember_more_or_less(&ctx).await;
    let router = production_router(&ctx);

    for (text, action) in phrases_with_action() {
        let result = router.route(&ctx, Utterance::text(text)).await;
        assert_eq!(result.skill_id, "playback-control", "{text:?}");
        assert_eq!(result.route_path, RoutePath::Claimed, "{text:?}");
        let outcome = result.result.expect("the skip turn succeeds as a refusal");
        assert_eq!(outcome.via, IntentVia::Regex, "{text:?}");
        assert_eq!(outcome.result["action"], action, "{text:?}: {}", outcome.result);
        assert_eq!(outcome.result["provider"], "bbc", "{text:?}: {}", outcome.result);
        assert_eq!(
            outcome.result["status"], "not_supported_for_provider",
            "{text:?}: {}",
            outcome.result
        );
        assert_eq!(
            outcome
                .confirmation
                .as_ref()
                .map(|c| c.text.as_str()),
            Some("there's nothing to skip on the radio"),
            "{text:?}"
        );
    }
}

// spec-pending (link on archive of skip-phrasings-claim-via-regex): skill-routing/next-one-previous-episode-and-spotify-track-requests-are-not-claimed-by-playback-control
#[tokio::test]
async fn stepping_and_spotify_track_phrases_are_not_claimed_by_playback_control() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let ctx = test_ctx(&dir);
    remember_more_or_less(&ctx).await;
    for text in ["next one", "previous episode"] {
        let claim = PlaybackControlSkill::new()
            .claim(&ctx, &Utterance::text(text))
            .await;
        assert!(claim.is_none(), "{text:?} is a stepping turn");
        assert!(
            BbcSkill::new().claim(&ctx, &Utterance::text(text)).await.is_some(),
            "{text:?} stays with BBC stepping"
        );
    }
    for text in ["play the track creep", "play the next track by radiohead on spotify"] {
        assert!(
            PlaybackControlSkill::new()
                .claim(&ctx, &Utterance::text(text))
                .await
                .is_none(),
            "{text:?} is a Spotify search"
        );
        assert!(
            SpotifySkill::new(ctx.state.spotify_client.clone(), ctx.state.playback.clone())
                .claim(&ctx, &Utterance::text(text))
                .await
                .is_some(),
            "{text:?} stays with Spotify"
        );
    }
}

/// "go back <dur>" keeps the time-based seek: the widened Previous pattern is
/// anchored, so it does not swallow a duration. Under BBC a Previous would be
/// the radio refusal; a seek is not.
#[tokio::test]
async fn go_back_with_a_duration_is_still_a_seek() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let ctx = test_ctx(&dir);
    remember_more_or_less(&ctx).await;
    let router = production_router(&ctx);

    let result = router.route(&ctx, Utterance::text("go back 5 minutes")).await;
    assert_eq!(result.skill_id, "playback-control");
    if let Ok(outcome) = result.result {
        assert_ne!(outcome.result["status"], "not_supported_for_provider", "{}", outcome.result);
    }
}
