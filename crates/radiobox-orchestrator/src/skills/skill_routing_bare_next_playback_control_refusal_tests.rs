//! skill-routing: with a BBC on-demand programme (More or Less) current, the
//! bare verb "next" is a playback-control turn, not an episode-stepping turn:
//! `PlaybackControlSkill` claims it ahead of `BbcSkill`, and BBC answers with
//! the existing "there's nothing to skip on the radio" refusal.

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

// spec: skill-routing/the-bare-verb-next-is-still-a-playback-control-turn
#[tokio::test]
async fn bare_next_with_bbc_on_demand_current_is_claimed_by_playback_control_and_refused() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let ctx = test_ctx(&dir);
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

    // Production order: PlaybackControl ahead of BBC and Spotify.
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(PlaybackControlSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(SpotifySkill::new(
            ctx.state.spotify_client.clone(),
            ctx.state.playback.clone(),
        )),
    ];
    let router = SkillRouter::new(skills, Box::new(Fallthrough));

    let result = router.route(&ctx, Utterance::text("next")).await;

    assert_eq!(result.skill_id, "playback-control");
    assert_eq!(result.route_path, RoutePath::Claimed);
    let outcome = result.result.expect("the skip turn succeeds as a refusal");
    assert_eq!(outcome.result["provider"], "bbc", "{}", outcome.result);
    assert_eq!(
        outcome.result["status"], "not_supported_for_provider",
        "{}",
        outcome.result
    );
    assert_eq!(
        outcome
            .confirmation
            .as_ref()
            .map(|c| c.text.as_str()),
        Some("there's nothing to skip on the radio")
    );
}
