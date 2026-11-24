//! Skill-routing: one skill's `SkillManifest` decides all three of its
//! routing properties: where it sits in the claim-phase dispatch list
//! (and that its `claim` is still called although `claims_via_regex` is
//! false), whether its id is in the picker's option set, and where its
//! prompt fragment and tools land in the aggregator.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use radiobox_voice::skill::{
    Claim, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use serde_json::{json, Value};

use super::{LlmAggregate, OrchestratorContext, PickerConfig, SkillRegistry, SkillRouter};
use crate::config::Config;
use crate::server::ServerState;

const FALLTHROUGH_ID: &str = "aggregator";

struct Fixture {
    id: &'static str,
    manifest: &'static SkillManifest,
    fragment: &'static str,
    tool: &'static str,
    claims: Arc<AtomicUsize>,
}

#[async_trait]
impl Skill<OrchestratorContext> for Fixture {
    fn id(&self) -> &'static str {
        self.id
    }
    fn manifest(&self) -> &'static SkillManifest {
        self.manifest
    }
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }
    async fn claim(&self, _ctx: &OrchestratorContext, _utt: &Utterance) -> Option<Claim> {
        self.claims.fetch_add(1, Ordering::SeqCst);
        None
    }
    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(self.fragment)
    }
    fn tool_subset(&self) -> Vec<Value> {
        vec![json!({ "type": "function", "function": { "name": self.tool } })]
    }
}

static FOO: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: true,
    aggregator_order: Some(50),
    before: &[],
};
static EARLY: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: Some(10),
    before: &[],
};
static LATE: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: Some(90),
    before: &[],
};
static JUMPER: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: None,
    before: &["foo"],
};
static FALLTHROUGH: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: false,
    aggregator_order: None,
    before: &[],
};

fn fixture(
    id: &'static str,
    manifest: &'static SkillManifest,
    claims: &Arc<AtomicUsize>,
) -> Box<dyn Skill<OrchestratorContext>> {
    let fragment: &'static str = Box::leak(format!("FRAGMENT-{id}").into_boxed_str());
    let tool: &'static str = Box::leak(format!("tool_{id}").into_boxed_str());
    Box::new(Fixture {
        id,
        manifest,
        fragment,
        tool,
        claims: claims.clone(),
    })
}

fn ids(skills: &[&Box<dyn Skill<OrchestratorContext>>]) -> Vec<&'static str> {
    skills.iter().map(|s| s.id()).collect()
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn test_ctx() -> OrchestratorContext {
    OrchestratorContext::new(ServerState::new(Config::test_default()).expect("state"))
}

// spec: skill-routing/a-skill-s-manifest-determines-all-three-of-its-routing-properties
#[tokio::test]
async fn foo_manifest_sets_dispatch_position_picker_option_and_aggregator_position() {
    let foo_claims = Arc::new(AtomicUsize::new(0));
    let other_claims = Arc::new(AtomicUsize::new(0));
    // Registration order: late, foo, early, jumper. Aggregator orders
    // (90, 50, 10) deliberately disagree with registration order.
    let registry = SkillRegistry::builder()
        .skill(fixture("late", &LATE, &other_claims))
        .skill(fixture("foo", &FOO, &foo_claims))
        .skill(fixture("early", &EARLY, &other_claims))
        .skill(fixture("jumper", &JUMPER, &other_claims))
        .build();

    // THEN: dispatch position derived from `before` + registration order.
    let dispatch: Vec<&'static str> = registry.dispatch_list().iter().map(|s| s.id()).collect();
    assert_eq!(dispatch, vec!["late", "early", "jumper", "foo"]);

    // AND: foo's fragment and tools sit at aggregator position 50.
    let agg = registry.aggregator_skills_in_order();
    assert_eq!(ids(&agg), vec!["early", "foo", "late"]);
    let aggregate = LlmAggregate::from_registry(&registry);
    let prompt = aggregate.system_prompt();
    let at = |frag: &str| {
        prompt
            .find(frag)
            .unwrap_or_else(|| panic!("aggregator prompt lacks {frag}: {prompt}"))
    };
    assert!(at("FRAGMENT-early") < at("FRAGMENT-foo"));
    assert!(at("FRAGMENT-foo") < at("FRAGMENT-late"));
    assert!(!prompt.contains("FRAGMENT-jumper"));
    assert_eq!(
        tool_names(aggregate.tools()),
        vec!["tool_early", "tool_foo", "tool_late"]
    );

    // AND: foo's id is in the option set of the picker built exactly as
    // `server.rs` builds it (`with_picker_from_registry`), and the
    // non-advertised skills' ids are not.
    let fallthrough = fixture("llm-fallthrough", &FALLTHROUGH, &other_claims);
    let router = SkillRouter::from_registry(registry, fallthrough)
        .with_picker_from_registry(PickerConfig::llm(FALLTHROUGH_ID));
    let options = router.picker.as_ref().expect("picker attached").valid_ids();
    let expected: HashSet<String> = ["foo", FALLTHROUGH_ID].iter().map(|s| s.to_string()).collect();
    assert_eq!(options, &expected);

    // THEN: claims_via_regex:false is declarative only — foo's `claim` is
    // still called in the claim phase, and it stays out only by returning None.
    let ctx = test_ctx();
    let claimed = router
        .route_claimed(&ctx, &Utterance::text("what is two plus two"))
        .await;
    assert!(claimed.is_none(), "no skill should have claimed");
    assert_eq!(foo_claims.load(Ordering::SeqCst), 1);
    assert_eq!(other_claims.load(Ordering::SeqCst), 3);
}
