//! light-control: an utterance naming a zone that is neither configured nor
//! an alias is not claimed by `ControlLightsSkill`, so the real
//! `SkillRouter` falls through to the aggregator.

mod http_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use http_common::test_config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::control_lights::runtime::LightsRuntime;
use radiobox_orchestrator::skills::control_lights::{
    ControlLightsSkill, LightCommand, LightZone, ZoneOutcome,
};
use radiobox_orchestrator::skills::{OrchestratorContext, RoutePath, SkillRouter};
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use serde_json::json;

/// Kitchen zone that records every command it receives.
struct RecordingZone {
    log: Arc<Mutex<Vec<LightCommand>>>,
}

#[async_trait]
impl LightZone for RecordingZone {
    fn name(&self) -> &str {
        "kitchen"
    }
    async fn set(&self, cmd: LightCommand) -> ZoneOutcome {
        self.log.lock().unwrap().push(cmd);
        ZoneOutcome::Ok {
            partial_failures: vec![],
        }
    }
}

/// Stand-in for the aggregator: always dispatches and counts how often.
struct AggregatorStub {
    dispatches: Arc<AtomicUsize>,
}

static AGGREGATOR_MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: false,
    aggregator_order: None,
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for AggregatorStub {
    fn id(&self) -> &'static str {
        "aggregator"
    }
    fn manifest(&self) -> &'static SkillManifest {
        &AGGREGATOR_MANIFEST
    }
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        self.dispatches.fetch_add(1, Ordering::SeqCst);
        Some(Ok(SkillOutcome {
            reply_text: None,
            via: IntentVia::Llm,
            tool: Some("aggregator".into()),
            result: json!({ "aggregated": utt.text }),
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: None,
            follow_up: None,
        }))
    }
}

// spec: light-control/unknown-zone-is-not-claimed
#[tokio::test]
async fn unconfigured_garage_zone_is_not_claimed_and_falls_through_to_aggregator() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let runtime = Arc::new(
        LightsRuntime::build(vec![(
            vec!["kitchen".to_string(), "the kitchen".to_string()],
            Arc::new(RecordingZone { log: log.clone() }) as Arc<dyn LightZone>,
        )])
        .expect("runtime"),
    );
    let ctx = OrchestratorContext::new(
        ServerState::new_with_lights(test_config(), Some(runtime.clone())).expect("state"),
    );
    let skill = ControlLightsSkill::new(runtime.clone());

    // The skill itself declines the utterance.
    let utt = Utterance::text("turn the garage lights on");
    assert!(
        skill.claim(&ctx, &utt).await.is_none(),
        "garage is not a configured zone or alias, so the skill must not claim"
    );

    // And the real router falls through to the aggregator.
    let dispatches = Arc::new(AtomicUsize::new(0));
    let router = SkillRouter::new(
        vec![Box::new(ControlLightsSkill::new(runtime))],
        Box::new(AggregatorStub {
            dispatches: dispatches.clone(),
        }),
    );
    let result = router.route(&ctx, utt).await;
    assert_eq!(result.skill_id, "aggregator");
    assert_eq!(result.route_path, RoutePath::AggregatorFallthrough);
    assert_eq!(dispatches.load(Ordering::SeqCst), 1);
    assert_eq!(
        result.result.expect("aggregator outcome").result["aggregated"],
        "turn the garage lights on"
    );
    assert!(log.lock().unwrap().is_empty(), "no zone may be driven");
}
