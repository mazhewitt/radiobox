//! Tool-schema constants and `ToolCall` → `Command` conversion.
//!
//! These schemas are the single source of truth: shipped to Gemma as the
//! function-calling surface, and destructured here into typed [`Command`]s.
//! When the MCP server is added later, it will reuse the same schemas.

use crate::types::{Command, PlaybackAction, VoiceError};
use anyhow::Result;
use serde_json::Value;

pub use radiobox_common::tool_schemas::tool_definitions;

/// Parsed tool call returned by the model.
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

/// Convert a parsed `ToolCall` into a typed `Command`, rejecting unknown tool
/// names and missing required fields.
pub fn tool_call_to_command(call: &ToolCall) -> Result<Command> {
    let args = &call.arguments;
    let heard_text = str_arg(&call.name, args, "heard_text")?.to_string();

    let cmd = match call.name.as_str() {
        "play_live_radio" => Command::PlayLiveRadio {
            station: str_arg(&call.name, args, "station")?.to_string(),
            heard_text,
        },
        "play_podcast" => Command::PlayPodcast {
            podcast: str_arg(&call.name, args, "podcast")?.to_string(),
            heard_text,
        },
        "play_programme" => Command::PlayProgramme {
            programme: str_arg(&call.name, args, "programme")?.to_string(),
            heard_text,
        },
        "search_bbc_sounds" => Command::Search {
            query: str_arg(&call.name, args, "query")?.to_string(),
            heard_text,
        },
        "playback_control" => {
            let raw = str_arg(&call.name, args, "action")?;
            let action = parse_action(raw).ok_or_else(|| VoiceError::BadArgument {
                tool: call.name.clone(),
                arg: "action".to_string(),
                got: raw.to_string(),
            })?;
            Command::PlaybackControl { action, heard_text }
        }
        "now_playing" => Command::NowPlaying { heard_text },
        other => {
            return Err(VoiceError::UnknownTool {
                name: other.to_string(),
            }
            .into())
        }
    };

    Ok(cmd)
}

fn str_arg<'a>(tool: &str, args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            VoiceError::MissingArgument {
                tool: tool.to_string(),
                arg: key.to_string(),
            }
            .into()
        })
}

fn parse_action(raw: &str) -> Option<PlaybackAction> {
    match raw.to_lowercase().replace([' ', '-'], "_").as_str() {
        "pause" => Some(PlaybackAction::Pause),
        "resume" | "play" | "unpause" => Some(PlaybackAction::Resume),
        "stop" => Some(PlaybackAction::Stop),
        "volume_up" | "louder" | "up" => Some(PlaybackAction::VolumeUp),
        "volume_down" | "quieter" | "down" | "softer" => Some(PlaybackAction::VolumeDown),
        "next" | "skip" => Some(PlaybackAction::Next),
        "previous" | "back" | "prev" => Some(PlaybackAction::Previous),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            name: name.to_string(),
            arguments: args,
        }
    }

    #[test]
    fn play_live_radio_parses() {
        let c = tool_call_to_command(&call(
            "play_live_radio",
            json!({"station": "Radio 4", "heard_text": "play Radio 4"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::PlayLiveRadio { ref station, .. } if station == "Radio 4"));
        assert_eq!(c.heard_text(), "play Radio 4");
    }

    #[test]
    fn play_podcast_parses() {
        let c = tool_call_to_command(&call(
            "play_podcast",
            json!({"podcast": "Desert Island Discs", "heard_text": "play Desert Island Discs"}),
        ))
        .unwrap();
        assert!(
            matches!(c, Command::PlayPodcast { ref podcast, .. } if podcast == "Desert Island Discs")
        );
    }

    #[test]
    fn play_programme_parses() {
        let c = tool_call_to_command(&call(
            "play_programme",
            json!({"programme": "Start the Week", "heard_text": "play Start the Week"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::PlayProgramme { .. }));
    }

    #[test]
    fn search_parses() {
        let c = tool_call_to_command(&call(
            "search_bbc_sounds",
            json!({"query": "nature programmes", "heard_text": "search for nature programmes"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::Search { ref query, .. } if query == "nature programmes"));
    }

    #[test]
    fn playback_control_pause() {
        let c = tool_call_to_command(&call(
            "playback_control",
            json!({"action": "pause", "heard_text": "pause"}),
        ))
        .unwrap();
        assert!(matches!(
            c,
            Command::PlaybackControl {
                action: PlaybackAction::Pause,
                ..
            }
        ));
    }

    #[test]
    fn playback_control_louder_alias() {
        let c = tool_call_to_command(&call(
            "playback_control",
            json!({"action": "louder", "heard_text": "turn it up"}),
        ))
        .unwrap();
        assert!(matches!(
            c,
            Command::PlaybackControl {
                action: PlaybackAction::VolumeUp,
                ..
            }
        ));
    }

    #[test]
    fn now_playing_parses() {
        let c = tool_call_to_command(&call(
            "now_playing",
            json!({"heard_text": "what's playing"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::NowPlaying { .. }));
    }

    #[test]
    fn unknown_tool_rejected() {
        let err = tool_call_to_command(&call("do_homework", json!({"heard_text": "x"})))
            .unwrap_err();
        assert!(err.to_string().contains("unknown tool"));
    }

    #[test]
    fn missing_heard_text_rejected() {
        let err =
            tool_call_to_command(&call("play_live_radio", json!({"station": "Radio 4"})))
                .unwrap_err();
        assert!(err.to_string().contains("heard_text"));
    }

    #[test]
    fn missing_station_rejected() {
        let err = tool_call_to_command(&call(
            "play_live_radio",
            json!({"heard_text": "play something"}),
        ))
        .unwrap_err();
        assert!(err.to_string().contains("station"));
    }

    #[test]
    fn bad_playback_action_rejected() {
        let err = tool_call_to_command(&call(
            "playback_control",
            json!({"action": "explode", "heard_text": "explode"}),
        ))
        .unwrap_err();
        assert!(err.to_string().contains("action"));
    }

    #[test]
    fn tool_definitions_has_six() {
        assert_eq!(tool_definitions().len(), 6);
    }
}
