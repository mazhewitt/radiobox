//! Decoder-level proofs for speech-understanding scenarios: a model tool
//! call is turned into the typed command the orchestrator dispatches.

use radiobox_voice::tools::{tool_call_to_command, ToolCall};
use radiobox_voice::types::ResolvedPlayable;
use serde_json::json;

// spec: speech-understanding/convert-tool-call-decodes-to-command-convert
#[test]
fn convert_tool_call_decodes_to_command_convert() {
    let c = tool_call_to_command(&ToolCall::new(
        "convert",
        json!({"value": 500, "from_unit": "ml", "to_unit": "cups", "heard_text": "how many cups in 500 ml"}),
    ))
    .unwrap();
    match c.playable {
        ResolvedPlayable::Convert {
            value,
            ref from_unit,
            ref to_unit,
            ref ingredient,
        } => {
            assert_eq!(value, 500.0);
            assert_eq!(from_unit, "ml");
            assert_eq!(to_unit, "cups");
            assert_eq!(*ingredient, None);
        }
        ref other => panic!("expected Convert, got {other:?}"),
    }
    assert_eq!(c.heard_text, "how many cups in 500 ml");
}

// spec: speech-understanding/convert-tool-call-with-ingredient-decodes-to-command-convert-with-ingredient
#[test]
fn convert_tool_call_with_ingredient_decodes_to_command_convert_with_ingredient() {
    let c = tool_call_to_command(&ToolCall::new(
        "convert",
        json!({"value": 1, "from_unit": "cup", "to_unit": "g", "ingredient": "flour", "heard_text": "how many grams in a cup of flour"}),
    ))
    .unwrap();
    match c.playable {
        ResolvedPlayable::Convert {
            value,
            ref from_unit,
            ref to_unit,
            ref ingredient,
        } => {
            assert_eq!(value, 1.0);
            assert_eq!(from_unit, "cup");
            assert_eq!(to_unit, "g");
            assert_eq!(ingredient.as_deref(), Some("flour"));
        }
        ref other => panic!("expected Convert, got {other:?}"),
    }
    assert_eq!(c.heard_text, "how many grams in a cup of flour");
}
