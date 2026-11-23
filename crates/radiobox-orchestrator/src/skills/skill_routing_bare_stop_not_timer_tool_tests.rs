//! speech-understanding: bare "stop" (no chime firing) is a playback-control
//! turn claimed by regex before any LLM call. Neither the timer skill
//! (`cancel_timer`) nor stop-everything selects it, and the turn runs the
//! existing radio-stop behaviour.

use radiobox_voice::skill::{Claim, IntentVia, Skill, SkillFailure, SkillOutcome, Utterance};
use serde_json::json;

use super::stop_everything::StopEverythingSkill;
use super::timer::TimerSkill;
use super::{OrchestratorContext, PlaybackControlSkill, RoutePath, SkillRouter};
use crate::config::Config;
use crate::server::ServerState;

fn test_ctx(dir: &tempfile::TempDir) -> OrchestratorContext {
    let cfg = Config {
        resolver_url: "http://127.0.0.1:9".to_string(),
        dry_run: true,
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

/// Stands in for the LLM aggregator: if the router ever reaches it, the
/// turn was not claimed by regex.
struct LlmFallthrough;

static LLM_FALLTHROUGH_MANIFEST: radiobox_voice::skill::SkillManifest =
    radiobox_voice::skill::SkillManifest {
        claims_via_regex: false,
        picker_advertised: false,
        aggregator_order: Some(0),
        before: &[],
    };

#[async_trait::async_trait]
impl Skill<OrchestratorContext> for LlmFallthrough {
    fn id(&self) -> &'static str {
        "llm-fallthrough"
    }
    fn manifest(&self) -> &'static radiobox_voice::skill::SkillManifest {
        &LLM_FALLTHROUGH_MANIFEST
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
            via: IntentVia::Llm,
            tool: Some("llm".to_string()),
            result: json!({ "skill": "llm-fallthrough" }),
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: None,
            follow_up: None,
        })
    }
}

// spec: speech-understanding/bare-stop-is-not-a-timer-tool
#[tokio::test]
async fn bare_stop_without_chime_is_regex_claimed_playback_stop_not_a_timer_tool() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let ctx = test_ctx(&dir);
    let utt = Utterance::text("stop");

    // Neither timer nor stop-everything would select bare "stop".
    assert!(
        TimerSkill::new().claim(&ctx, &utt).await.is_none(),
        "TimerSkill must not claim bare 'stop' (cancel_timer)"
    );
    assert!(
        StopEverythingSkill::new().claim(&ctx, &utt).await.is_none(),
        "StopEverythingSkill must not claim bare 'stop' (stop_everything)"
    );

    // Production relative order: PlaybackControl, StopEverything, Timer.
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(PlaybackControlSkill::new()),
        Box::new(StopEverythingSkill::new()),
        Box::new(TimerSkill::new()),
    ];
    let router = SkillRouter::new(skills, Box::new(LlmFallthrough));

    let result = router.route(&ctx, utt).await;

    assert_eq!(result.skill_id, "playback-control");
    assert_eq!(result.route_path, RoutePath::Claimed, "claimed before any LLM call");
    let outcome = result.result.expect("bare stop succeeds");
    assert_eq!(outcome.via, IntentVia::Regex);
    assert_eq!(outcome.tool.as_deref(), Some("playback_control"));
    assert_eq!(outcome.result["action"], "stop", "{}", outcome.result);
    // Existing radio-stop behaviour: resolver stop ran and reports stopped.
    assert_eq!(outcome.result["playback"]["state"], "stopped", "{}", outcome.result);
}
