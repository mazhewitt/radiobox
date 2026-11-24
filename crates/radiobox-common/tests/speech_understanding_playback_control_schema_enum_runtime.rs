//! `speech-understanding`: the `playback_control` tool schema's `action`
//! enum equals the ten runtime wire values, and every one deserialises to a
//! `PlaybackControlRequestAction` via its snake_case serde rename.

use radiobox_common::skill_prompts::playback_control_tools;
use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use serde_json::Value;
use std::collections::BTreeSet;

// spec: speech-understanding/schema-enum-matches-the-runtime-enum
#[test]
fn playback_control_schema_enum_matches_runtime_wire_enum() {
    let tools = playback_control_tools();
    let tool = tools
        .iter()
        .find(|t| t["function"]["name"] == "playback_control")
        .expect("playback_control schema");
    let values: Vec<String> = tool["function"]["parameters"]["properties"]["action"]["enum"]
        .as_array()
        .expect("action enum")
        .iter()
        .map(|v| v.as_str().expect("string enum value").to_string())
        .collect();

    let expected: BTreeSet<String> = [
        "pause",
        "resume",
        "stop",
        "next",
        "previous",
        "restart",
        "back_to_live",
        "volume_up",
        "volume_down",
        "seek_relative",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let got: BTreeSet<String> = values.iter().cloned().collect();
    assert_eq!(values.len(), got.len(), "duplicate enum values: {values:?}");
    assert_eq!(got, expected);

    for v in &values {
        let action: PlaybackControlRequestAction =
            serde_json::from_value(Value::String(v.clone()))
                .unwrap_or_else(|e| panic!("`{v}` does not deserialise: {e}"));
        assert_eq!(
            serde_json::to_value(action).expect("serialise"),
            Value::String(v.clone()),
            "`{v}` must round-trip through its snake_case rename"
        );
    }
}
