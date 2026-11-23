//! Speech-understanding: the default aggregator assembly (the boot-time
//! registry `ServerState::new` builds and hands to `LlmAggregate`) registers
//! exactly one `MathsSkill`, and that skill contributes exactly the
//! `calculate` and `convert` schemas to the aggregator's tool union.

use radiobox_common::skill_prompts::{calculate_schema, convert_schema};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::MathsSkill;
use radiobox_voice::skill::Skill as _;

// spec: speech-understanding/aggregator-includes-the-maths-skill-at-the-registered-skill-level
#[test]
fn default_aggregator_registers_one_maths_skill_with_calculate_and_convert_tools() {
    let state = ServerState::new(Config::test_default()).expect("state");

    let ids = state.skill_router.skill_ids();
    let maths_count = ids.iter().filter(|id| **id == "maths").count();
    assert_eq!(
        maths_count, 1,
        "the default registry must hold exactly one maths skill: {ids:?}"
    );

    let maths = MathsSkill::new();
    assert_eq!(maths.id(), "maths");
    assert_eq!(
        maths.tool_subset(),
        vec![calculate_schema(), convert_schema()],
        "MathsSkill::tool_subset must be exactly [calculate, convert]"
    );

    // The aggregator that was actually built carries the maths skill's
    // tool_subset in its union: [calculate, convert], once, contiguous.
    let tools = &state.aggregator_warm_prefix.tools;
    let calculate = calculate_schema();
    let convert = convert_schema();
    assert_eq!(
        tools.iter().filter(|t| **t == calculate).count(),
        1,
        "the built aggregator must carry calculate exactly once"
    );
    assert_eq!(
        tools.iter().filter(|t| **t == convert).count(),
        1,
        "the built aggregator must carry convert exactly once"
    );
    let expected = [calculate, convert];
    assert!(
        tools.windows(2).any(|w| w == expected),
        "the built aggregator must hold the maths tool_subset [calculate, convert] as one contribution"
    );
}
