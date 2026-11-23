//! A model that still emits the retired `search_bbc_sounds` tool must take
//! the ordinary unknown-tool path: parsing yields `VoiceError::UnknownTool`
//! (the same error any unrecognised name gets) and no `ParsedCommand`, so
//! there is no playable to dispatch and nothing is played.

use radiobox_voice::tools::{tool_call_to_command, ToolCall};
use radiobox_voice::types::VoiceError;
use serde_json::json;

fn unknown_tool_name(result: anyhow::Result<radiobox_voice::types::ParsedCommand>) -> String {
    let err = match result {
        Ok(cmd) => panic!("expected the unknown-tool error, got a playable command {cmd:?}"),
        Err(err) => err,
    };
    match err.downcast_ref::<VoiceError>() {
        Some(VoiceError::UnknownTool { name }) => name.clone(),
        _ => panic!("expected VoiceError::UnknownTool, got {err}"),
    }
}

// spec: mcp-tool-surface/a-model-that-still-emits-the-retired-tool-takes-the-unknown-tool-path
#[test]
fn retired_search_bbc_sounds_call_is_unknown_tool_and_plays_nothing() {
    let args = json!({
        "query": "nature programmes",
        "heard_text": "search for nature programmes"
    });

    let retired = tool_call_to_command(&ToolCall::new("search_bbc_sounds", args.clone()));
    assert_eq!(unknown_tool_name(retired), "search_bbc_sounds");

    // The error is the ordinary one: an invented name takes the identical path.
    let invented = tool_call_to_command(&ToolCall::new("no_such_tool", args));
    assert_eq!(unknown_tool_name(invented), "no_such_tool");
}
