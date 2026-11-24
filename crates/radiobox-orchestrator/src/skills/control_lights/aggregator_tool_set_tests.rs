//! The lights tool as the aggregator sees it: an `LlmAggregate` built
//! from the registered skill carries `control_lights_zone_set` with the
//! parameter shape the skill-routing spec names.

use std::sync::Arc;

use radiobox_voice::Skill;

use super::tests_common::{fixture_zone, runtime_with};
use super::ControlLightsSkill;
use crate::skills::llm_fallthrough::LlmAggregate;
use crate::skills::OrchestratorContext;

// spec: skill-routing/skill-is-in-the-aggregator-tool-set
#[test]
fn aggregator_tool_list_contains_control_lights_zone_set_with_spec_parameters() {
    let (kitchen, _) = fixture_zone("kitchen");
    let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> =
        vec![Box::new(ControlLightsSkill::new(Arc::new(runtime)))];
    let aggregate = LlmAggregate::from_skills(&skills);

    let tool = aggregate
        .tools()
        .iter()
        .find(|t| t["function"]["name"] == "control_lights_zone_set")
        .expect("aggregator tool list contains control_lights_zone_set");
    let params = &tool["function"]["parameters"];
    let props = &params["properties"];

    assert_eq!(props["zone"]["type"], "string");
    assert_eq!(props["state"]["type"], "string");
    assert_eq!(props["state"]["enum"], serde_json::json!(["on", "off"]));
    assert_eq!(props["description"]["type"], "string");
    let desc = props["description"]["description"]
        .as_str()
        .expect("description param is documented");
    assert!(
        desc.contains("instead of `state`"),
        "description is given instead of state: {desc}"
    );
    assert!(
        desc.to_lowercase().contains("colour / white-tone / scene"),
        "description is documented as a colour, white tone or scene: {desc}"
    );
    assert_eq!(props["heard_text"]["type"], "string");

    let required: Vec<&str> = params["required"]
        .as_array()
        .expect("required is an array")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(required.contains(&"zone"), "zone is required: {required:?}");
    assert!(
        required.contains(&"heard_text"),
        "heard_text is required: {required:?}"
    );
}
