//! Skill-routing: a skill whose manifest declares `before` on an id that no
//! registered skill carries makes `SkillRegistry::build` panic, and the
//! panic message names the unknown id.

use std::panic::{catch_unwind, AssertUnwindSafe};

use async_trait::async_trait;
use radiobox_orchestrator::skills::{OrchestratorContext, SkillRegistry};
use radiobox_voice::skill::{Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance};

struct FixtureSkill {
    manifest: &'static SkillManifest,
}

#[async_trait]
impl Skill<OrchestratorContext> for FixtureSkill {
    fn id(&self) -> &'static str {
        "fixture"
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
}

// spec: skill-routing/an-unknown-before-reference-fails-at-registry-construction
#[test]
fn unknown_before_reference_panics_naming_the_unknown_id() {
    static M: SkillManifest = SkillManifest {
        claims_via_regex: true,
        picker_advertised: false,
        aggregator_order: Some(0),
        before: &["does-not-exist"],
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        SkillRegistry::builder()
            .skill(Box::new(FixtureSkill { manifest: &M }))
            .build()
    }));
    let payload = match result {
        Ok(_) => panic!("registry construction succeeded with an unknown `before` id"),
        Err(payload) => payload,
    };
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .expect("panic payload is a string");
    assert!(
        message.contains("does-not-exist"),
        "panic message does not name the unknown id: {message}"
    );
}
