//! Tool-schema constants and `ToolCall` → `Command` conversion.
//!
//! These schemas are the single source of truth: shipped to Gemma as the
//! function-calling surface, and destructured here into typed [`Command`]s.
//! When the MCP server is added later, it will reuse the same schemas.

use crate::types::{Command, PlaybackAction, VoiceError};
use anyhow::Result;
use serde_json::{json, Value};

/// Parsed tool call returned by the model.
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

/// All six tool definitions, ready to be serialised into the
/// `tools` array of an OpenAI-compat chat request.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        play_live_radio_schema(),
        play_podcast_schema(),
        play_programme_schema(),
        search_schema(),
        playback_control_schema(),
        now_playing_schema(),
    ]
}

fn play_live_radio_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "play_live_radio",
            "description": "Start playing a live BBC radio station such as Radio 1, 2, 3, 4, \
                            4 Extra, 5 Live, 6 Music, BBC World Service, or BBC Asian Network.",
            "parameters": {
                "type": "object",
                "properties": {
                    "station": {
                        "type": "string",
                        "description": "Human-readable station name as the user said it \
                                        (e.g. 'Radio 4', 'Radio Four', '6 Music'). The downstream \
                                        resolver maps this to a canonical station ID."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["station", "heard_text"]
            }
        }
    })
}

fn play_podcast_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "play_podcast",
            "description": "Play any named BBC radio series, podcast, or regular programme the \
                            user asks for by name. Examples: In Our Time, Desert Island Discs, \
                            The Today programme, Today, Woman's Hour, More or Less, From Our Own \
                            Correspondent, Start the Week, The News Quiz, The Archers, The Rest \
                            is History. If the user says 'play X' or 'put on X' where X is the \
                            name of a BBC show (not a live station), use this tool. Prefer this \
                            over play_programme whenever the request could plausibly be a \
                            recurring BBC series.",
            "parameters": {
                "type": "object",
                "properties": {
                    "podcast": {
                        "type": "string",
                        "description": "Human-readable podcast name as the user said it."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["podcast", "heard_text"]
            }
        }
    })
}

fn play_programme_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "play_programme",
            "description": "Play a specific one-off BBC episode or special — only when the user \
                            names something that is clearly NOT a recurring series. If the \
                            request could be a regular BBC show, use play_podcast instead.",
            "parameters": {
                "type": "object",
                "properties": {
                    "programme": {
                        "type": "string",
                        "description": "Human-readable programme name as the user said it."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["programme", "heard_text"]
            }
        }
    })
}

fn search_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "search",
            "description": "Search the BBC catalogue for programmes matching a free-text query. \
                            Use this when the user asks to find something rather than to play a \
                            specific named station or podcast.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Free-text search query."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["query", "heard_text"]
            }
        }
    })
}

fn playback_control_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "playback_control",
            "description": "Only for literal playback commands that control audio already \
                            playing: 'pause', 'stop', 'resume', 'louder', 'quieter', 'turn it \
                            up', 'turn it down', 'next', 'previous'. Do NOT use this tool when \
                            the user says 'play <name>' or 'put on <name>' — those are requests \
                            to start new content, not control current playback, even if the \
                            name happens to contain words like 'more', 'up', 'down', 'next'.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "pause", "resume", "stop",
                            "volume_up", "volume_down",
                            "next", "previous"
                        ],
                        "description": "The control to apply."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["action", "heard_text"]
            }
        }
    })
}

fn now_playing_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "now_playing",
            "description": "Report what is currently playing (e.g. 'what's on', 'what am I \
                            listening to').",
            "parameters": {
                "type": "object",
                "properties": {
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["heard_text"]
            }
        }
    })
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
        "search" => Command::Search {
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
            "search",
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
