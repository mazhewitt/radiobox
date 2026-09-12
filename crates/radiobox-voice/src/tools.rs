//! Tool-schema constants and `ToolCall` → `Command` conversion.
//!
//! These schemas are the single source of truth: shipped to Gemma as the
//! function-calling surface, and destructured here into typed [`Command`]s.
//! When the MCP server is added later, it will reuse the same schemas.

use crate::types::{Command, PlaybackAction, VoiceError};
use anyhow::Result;
use serde_json::Value;

/// Parsed tool call returned by the model.
///
/// `salvaged` is the low-trust provenance signal for
/// `salvaged-state-change-announce-undo`: `true` when this call was
/// recovered by [`crate::ollama::salvage_prose_tool_call`] (the model
/// replied with prose instead of a structured `tool_calls` entry) rather
/// than parsed from the structured happy path. Named generically (not
/// `salvaged_from_prose`) so other retry/fallback extraction paths can
/// set it later without a rename; today only prose-salvage sets it.
/// Dispatchers that arm state-changing intents (e.g. `TimerSkill`) read
/// this to decide whether the confirmation must carry an undo hint —
/// see `openspec/changes/salvaged-state-change-announce-undo/`.
#[derive(Debug, Clone, Default)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
    pub salvaged: bool,
}

impl ToolCall {
    /// Structured happy-path construction: `salvaged = false`.
    pub fn new(name: impl Into<String>, arguments: Value) -> Self {
        Self {
            name: name.into(),
            arguments,
            salvaged: false,
        }
    }

    /// Construction for a call recovered via prose-salvage (or, later,
    /// another retry/fallback extraction path): `salvaged = true`.
    pub fn salvaged(name: impl Into<String>, arguments: Value) -> Self {
        Self {
            name: name.into(),
            arguments,
            salvaged: true,
        }
    }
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
        "play_audio" => Command::PlayAudio {
            name: str_arg(&call.name, args, "name")?.to_string(),
            episode: args
                .get("episode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            heard_text,
        },
        "list_episodes" => Command::ListEpisodes {
            name: str_arg(&call.name, args, "name")?.to_string(),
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
        "add_to_shopping_list" => Command::AddToShoppingList {
            item: str_arg(&call.name, args, "item")?.to_string(),
            heard_text,
        },
        "start_timer" => Command::StartTimer {
            duration_secs: u64_arg(&call.name, args, "duration_secs")?,
            heard_text,
        },
        "cancel_timer" => Command::CancelTimer { heard_text },
        "pause_timer" => Command::PauseTimer { heard_text },
        "resume_timer" => Command::ResumeTimer { heard_text },
        "extend_timer" => Command::ExtendTimer {
            delta_secs: u64_arg(&call.name, args, "delta_secs")?,
            heard_text,
        },
        "query_timer" => Command::QueryTimer { heard_text },
        "stop_everything" => Command::StopEverything { heard_text },
        "weather_query" => {
            // The prompts say "default to today when the user doesn't
            // specify a horizon" — but Gemma sometimes interprets that
            // as "omit the field" rather than "set it to today". Defend
            // against that by treating missing/empty horizon as "today"
            // instead of failing the whole turn.
            let horizon = match args.get("horizon").and_then(Value::as_str) {
                Some("today") | Some("tomorrow") | Some("this_week") => args
                    .get("horizon")
                    .and_then(Value::as_str)
                    .unwrap()
                    .to_string(),
                None => "today".to_string(),
                Some(other) => {
                    return Err(VoiceError::BadArgument {
                        tool: call.name.clone(),
                        arg: "horizon".to_string(),
                        got: other.to_string(),
                    }
                    .into());
                }
            };
            let location = args
                .get("location")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            Command::WeatherQuery {
                horizon,
                location,
                heard_text,
            }
        }
        "play_spotify" => {
            let pick = |name: &str| -> Option<String> {
                args.get(name)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            Command::PlaySpotify {
                track: pick("track"),
                album: pick("album"),
                artist: pick("artist"),
                playlist: pick("playlist"),
                show: pick("show"),
                genre: pick("genre"),
                year: pick("year"),
                episode: pick("episode"),
                query: pick("query"),
                heard_text,
            }
        }
        "calculate" => Command::Calculate {
            expression: str_arg(&call.name, args, "expression")?.to_string(),
            heard_text,
        },
        "convert" => {
            let pick_opt = |name: &str| -> Option<String> {
                args.get(name)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            Command::Convert {
                value: f64_arg(&call.name, args, "value")?,
                from_unit: str_arg(&call.name, args, "from_unit")?.to_string(),
                to_unit: str_arg(&call.name, args, "to_unit")?.to_string(),
                ingredient: pick_opt("ingredient"),
                heard_text,
            }
        }
        "waste_collection_query" => Command::WasteCollectionQuery {
            stream: str_arg(&call.name, args, "stream")?.to_string(),
            heard_text,
        },
        "help" => Command::Help {
            topic: opt_str_arg(args, "topic"),
            subtopic: opt_str_arg(args, "subtopic"),
            heard_text,
        },
        "control_lights_zone_set" => {
            // A lights command is EITHER a binary `state` ({on, off}) OR a
            // colour/white/scene `description`. A description present takes
            // precedence (a colour command implies on); otherwise `state`
            // is required and must be on/off.
            let zone = str_arg(&call.name, args, "zone")?.to_string();
            let description = args
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(description) = description {
                Command::ControlLightsZoneSet {
                    zone,
                    on: true,
                    description: Some(description),
                    heard_text,
                }
            } else {
                let state = str_arg(&call.name, args, "state")?;
                let on = match state {
                    "on" => true,
                    "off" => false,
                    other => {
                        return Err(VoiceError::BadArgument {
                            tool: call.name.clone(),
                            arg: "state".to_string(),
                            got: other.to_string(),
                        }
                        .into())
                    }
                };
                Command::ControlLightsZoneSet {
                    zone,
                    on,
                    description: None,
                    heard_text,
                }
            }
        }
        other => {
            return Err(VoiceError::UnknownTool {
                name: other.to_string(),
            }
            .into())
        }
    };

    Ok(cmd)
}

fn u64_arg(tool: &str, args: &Value, key: &str) -> Result<u64> {
    let v = args.get(key).ok_or_else(|| VoiceError::MissingArgument {
        tool: tool.to_string(),
        arg: key.to_string(),
    })?;
    v.as_u64().ok_or_else(|| {
        VoiceError::BadArgument {
            tool: tool.to_string(),
            arg: key.to_string(),
            got: v.to_string(),
        }
        .into()
    })
}

fn f64_arg(tool: &str, args: &Value, key: &str) -> Result<f64> {
    let v = args.get(key).ok_or_else(|| VoiceError::MissingArgument {
        tool: tool.to_string(),
        arg: key.to_string(),
    })?;
    v.as_f64().ok_or_else(|| {
        VoiceError::BadArgument {
            tool: tool.to_string(),
            arg: key.to_string(),
            got: v.to_string(),
        }
        .into()
    })
}

/// Optional string argument: absent, non-string, or empty/whitespace all
/// collapse to `None` (the model sometimes emits `""` for an omitted
/// optional field).
fn opt_str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn str_arg<'a>(tool: &str, args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key).and_then(|v| v.as_str()).ok_or_else(|| {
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
        "restart" | "play_again" | "start_over" => Some(PlaybackAction::Restart),
        "back_to_live" | "go_live" | "catch_up" | "return_to_live" => {
            Some(PlaybackAction::BackToLive)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall::new(name, args)
    }

    #[test]
    fn help_parses_with_topic_and_subtopic() {
        let c = tool_call_to_command(&call(
            "help",
            json!({"topic": "timers", "subtopic": "multiple", "heard_text": "can I set two timers"}),
        ))
        .unwrap();
        match c {
            Command::Help {
                topic, subtopic, ..
            } => {
                assert_eq!(topic.as_deref(), Some("timers"));
                assert_eq!(subtopic.as_deref(), Some("multiple"));
            }
            other => panic!("expected Help, got {other:?}"),
        }
    }

    #[test]
    fn bare_help_parses_with_no_topic() {
        let c =
            tool_call_to_command(&call("help", json!({"heard_text": "what can you do"}))).unwrap();
        assert!(matches!(
            c,
            Command::Help {
                topic: None,
                subtopic: None,
                ..
            }
        ));
    }

    #[test]
    fn help_empty_string_args_collapse_to_none() {
        // nvfp4 sometimes emits "" for an omitted optional field.
        let c = tool_call_to_command(&call(
            "help",
            json!({"topic": "", "subtopic": "  ", "heard_text": "what can you do"}),
        ))
        .unwrap();
        assert!(matches!(
            c,
            Command::Help {
                topic: None,
                subtopic: None,
                ..
            }
        ));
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
    fn play_audio_parses() {
        let c = tool_call_to_command(&call(
            "play_audio",
            json!({"name": "Desert Island Discs", "heard_text": "play Desert Island Discs"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::PlayAudio { ref name, .. } if name == "Desert Island Discs"));
    }

    #[test]
    fn play_audio_picks_episode_selector() {
        let c = tool_call_to_command(&call(
            "play_audio",
            json!({
                "name": "More or Less",
                "episode": "  previous  ",
                "heard_text": "play the previous More or Less"
            }),
        ))
        .unwrap();
        match c {
            Command::PlayAudio { name, episode, .. } => {
                assert_eq!(name, "More or Less");
                assert_eq!(episode.as_deref(), Some("previous"));
            }
            other => panic!("expected PlayAudio, got {other:?}"),
        }
    }

    #[test]
    fn list_episodes_parses() {
        let c = tool_call_to_command(&call(
            "list_episodes",
            json!({
                "name": "More or Less",
                "heard_text": "what other more or less episodes are there"
            }),
        ))
        .unwrap();
        match c {
            Command::ListEpisodes {
                ref name,
                ref heard_text,
            } => {
                assert_eq!(name, "More or Less");
                assert_eq!(heard_text, "what other more or less episodes are there");
            }
            other => panic!("expected ListEpisodes, got {other:?}"),
        }
        assert_eq!(c.tool_name(), "list_episodes");
    }

    #[test]
    fn play_audio_without_episode_is_none() {
        for args in [
            json!({"name": "More or Less", "heard_text": "play More or Less"}),
            json!({"name": "More or Less", "episode": "   ", "heard_text": "play More or Less"}),
        ] {
            let c = tool_call_to_command(&call("play_audio", args)).unwrap();
            match c {
                Command::PlayAudio { episode, .. } => assert_eq!(episode, None),
                other => panic!("expected PlayAudio, got {other:?}"),
            }
        }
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
        let err =
            tool_call_to_command(&call("do_homework", json!({"heard_text": "x"}))).unwrap_err();
        assert!(err.to_string().contains("unknown tool"));
    }

    #[test]
    fn missing_heard_text_rejected() {
        let err = tool_call_to_command(&call("play_live_radio", json!({"station": "Radio 4"})))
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
    fn default_intent_tools_count() {
        // 6 original + 7 voice-timers + 1 weather + 1 spotify + 2 maths
        // + 1 waste-collection + 1 control-lights. `play_spotify` was
        // added to the aggregator union as an ASR-degraded safety net —
        // see `feedback_add_play_spotify_to_aggregator`.
        // `waste_collection_query` was added by `add-waste-collection-skill`.
        // `control_lights_zone_set` was added by `control-lights-skill`
        // as the aggregator-safety-net entry for lights utterances when
        // the regex claim misses.
        // `help` was added by `voice-help` — the retrieval-only help
        // selector (spoken text stays human-authored).
        // `list_episodes` was added by `bbc-episode-topic-and-list` —
        // the spoken-list tool, part of the BBC subset and so of the
        // aggregator union.
        assert_eq!(
            radiobox_common::skill_prompts::default_intent_tools().len(),
            21
        );
    }

    #[test]
    fn start_timer_parses() {
        let c = tool_call_to_command(&call(
            "start_timer",
            json!({"duration_secs": 600, "heard_text": "set a 10 minute timer"}),
        ))
        .unwrap();
        assert!(matches!(
            c,
            Command::StartTimer {
                duration_secs: 600,
                ..
            }
        ));
    }

    #[test]
    fn start_timer_missing_duration_rejected() {
        let err = tool_call_to_command(&call("start_timer", json!({"heard_text": "set a timer"})))
            .unwrap_err();
        assert!(err.to_string().contains("duration_secs"));
    }

    #[test]
    fn cancel_timer_parses() {
        let c = tool_call_to_command(&call(
            "cancel_timer",
            json!({"heard_text": "cancel the timer"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::CancelTimer { .. }));
    }

    #[test]
    fn control_lights_zone_set_parses_on() {
        let c = tool_call_to_command(&call(
            "control_lights_zone_set",
            json!({"zone": "kitchen", "state": "on", "heard_text": "kitchen lights on"}),
        ))
        .unwrap();
        match c {
            Command::ControlLightsZoneSet { zone, on, .. } => {
                assert_eq!(zone, "kitchen");
                assert!(on);
            }
            other => panic!("expected ControlLightsZoneSet, got {other:?}"),
        }
    }

    #[test]
    fn control_lights_zone_set_parses_off() {
        let c = tool_call_to_command(&call(
            "control_lights_zone_set",
            json!({"zone": "balcony", "state": "off", "heard_text": "balcony lights off"}),
        ))
        .unwrap();
        match c {
            Command::ControlLightsZoneSet { zone, on, .. } => {
                assert_eq!(zone, "balcony");
                assert!(!on);
            }
            other => panic!("expected ControlLightsZoneSet, got {other:?}"),
        }
    }

    #[test]
    fn control_lights_zone_set_parses_colour_description() {
        let c = tool_call_to_command(&call(
            "control_lights_zone_set",
            json!({"zone": "balcony", "description": "sea green", "heard_text": "balcony lights sea green"}),
        ))
        .unwrap();
        match c {
            Command::ControlLightsZoneSet {
                zone,
                on,
                description,
                ..
            } => {
                assert_eq!(zone, "balcony");
                // A colour command implies on.
                assert!(on);
                assert_eq!(description.as_deref(), Some("sea green"));
            }
            other => panic!("expected ControlLightsZoneSet, got {other:?}"),
        }
    }

    #[test]
    fn control_lights_zone_set_description_takes_precedence_over_state() {
        // If both arrive, the colour description wins (a colour command
        // implies on; we never silently drop it).
        let c = tool_call_to_command(&call(
            "control_lights_zone_set",
            json!({"zone": "balcony", "state": "off", "description": "amber", "heard_text": "balcony amber"}),
        ))
        .unwrap();
        match c {
            Command::ControlLightsZoneSet {
                description, on, ..
            } => {
                assert_eq!(description.as_deref(), Some("amber"));
                assert!(on);
            }
            other => panic!("expected ControlLightsZoneSet, got {other:?}"),
        }
    }

    #[test]
    fn control_lights_zone_set_rejects_brightness_state() {
        let err = tool_call_to_command(&call(
            "control_lights_zone_set",
            json!({"zone": "kitchen", "state": "50", "heard_text": "kitchen lights fifty percent"}),
        ))
        .unwrap_err();
        assert!(err.to_string().contains("state"));
    }

    #[test]
    fn extend_timer_parses() {
        let c = tool_call_to_command(&call(
            "extend_timer",
            json!({"delta_secs": 300, "heard_text": "add 5 minutes"}),
        ))
        .unwrap();
        assert!(matches!(
            c,
            Command::ExtendTimer {
                delta_secs: 300,
                ..
            }
        ));
    }

    #[test]
    fn stop_everything_parses() {
        let c = tool_call_to_command(&call(
            "stop_everything",
            json!({"heard_text": "stop everything"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::StopEverything { .. }));
    }

    #[test]
    fn waste_collection_query_parses() {
        let c = tool_call_to_command(&call(
            "waste_collection_query",
            json!({
                "stream": "karton",
                "heard_text": "when is the next cardboard collection"
            }),
        ))
        .unwrap();
        assert!(matches!(
            c,
            Command::WasteCollectionQuery { ref stream, .. } if stream == "karton"
        ));
    }

    #[test]
    fn waste_collection_query_any_stream_parses() {
        let c = tool_call_to_command(&call(
            "waste_collection_query",
            json!({"stream": "any", "heard_text": "what's the next collection"}),
        ))
        .unwrap();
        assert!(matches!(
            c,
            Command::WasteCollectionQuery { ref stream, .. } if stream == "any"
        ));
    }

    #[test]
    fn waste_collection_query_missing_stream_errors() {
        let err = tool_call_to_command(&call(
            "waste_collection_query",
            json!({"heard_text": "when is the next collection"}),
        ))
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("waste_collection_query"));
        assert!(msg.contains("stream"));
    }

    #[test]
    fn add_to_shopping_list_parses() {
        let c = tool_call_to_command(&call(
            "add_to_shopping_list",
            json!({"item": "spaghetti", "heard_text": "add spaghetti to the shopping list"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::AddToShoppingList { ref item, .. } if item == "spaghetti"));
    }

    #[test]
    fn weather_query_today_parses() {
        let c = tool_call_to_command(&call(
            "weather_query",
            json!({"horizon": "today", "heard_text": "what's the weather"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::WeatherQuery { ref horizon, .. } if horizon == "today"));
    }

    #[test]
    fn weather_query_tomorrow_parses() {
        let c = tool_call_to_command(&call(
            "weather_query",
            json!({"horizon": "tomorrow", "heard_text": "what's the weather tomorrow"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::WeatherQuery { ref horizon, .. } if horizon == "tomorrow"));
    }

    #[test]
    fn weather_query_this_week_parses() {
        let c = tool_call_to_command(&call(
            "weather_query",
            json!({"horizon": "this_week", "heard_text": "what's the forecast for this week"}),
        ))
        .unwrap();
        assert!(matches!(c, Command::WeatherQuery { ref horizon, .. } if horizon == "this_week"));
    }

    #[test]
    fn weather_query_with_location_parses() {
        let c = tool_call_to_command(&call(
            "weather_query",
            json!({"horizon": "today", "location": "Flims", "heard_text": "what's the weather in Flims"}),
        ))
        .unwrap();
        match c {
            Command::WeatherQuery {
                horizon, location, ..
            } => {
                assert_eq!(horizon, "today");
                assert_eq!(location.as_deref(), Some("Flims"));
            }
            other => panic!("expected WeatherQuery, got {other:?}"),
        }
    }

    #[test]
    fn weather_query_no_location_key_yields_none() {
        let c = tool_call_to_command(&call(
            "weather_query",
            json!({"horizon": "today", "heard_text": "what's the weather"}),
        ))
        .unwrap();
        match c {
            Command::WeatherQuery {
                horizon, location, ..
            } => {
                assert_eq!(horizon, "today");
                assert_eq!(location, None);
            }
            other => panic!("expected WeatherQuery, got {other:?}"),
        }
    }

    #[test]
    fn weather_query_empty_location_becomes_none() {
        for empty in &["", "  "] {
            let c = tool_call_to_command(&call(
                "weather_query",
                json!({"horizon": "today", "location": empty, "heard_text": "weather"}),
            ))
            .unwrap();
            match c {
                Command::WeatherQuery { location, .. } => {
                    assert_eq!(
                        location, None,
                        "empty/whitespace location {empty:?} should become None"
                    );
                }
                other => panic!("expected WeatherQuery, got {other:?}"),
            }
        }
    }

    #[test]
    fn weather_query_bad_horizon_rejected() {
        let err = tool_call_to_command(&call(
            "weather_query",
            json!({"horizon": "next_year", "heard_text": "weather next year"}),
        ))
        .unwrap_err();
        assert!(err.to_string().contains("horizon"));
    }

    /// Gemma sometimes drops `horizon` when the user gives no temporal cue
    /// (e.g. "what's the weather in toodle bumpf"). The parser defaults to
    /// "today" rather than failing the whole turn — matches what the
    /// scoped/aggregator prompts tell the model to do.
    #[test]
    fn weather_query_missing_horizon_defaults_to_today() {
        let c = tool_call_to_command(&call(
            "weather_query",
            json!({"heard_text": "what's the weather"}),
        ))
        .unwrap();
        match c {
            Command::WeatherQuery {
                horizon, location, ..
            } => {
                assert_eq!(horizon, "today");
                assert_eq!(location, None);
            }
            other => panic!("expected WeatherQuery, got {other:?}"),
        }
    }

    #[test]
    fn weather_query_missing_horizon_with_location_defaults_to_today() {
        let c = tool_call_to_command(&call(
            "weather_query",
            json!({"location": "Toodle Bumpf", "heard_text": "what's the weather in toodle bumpf"}),
        ))
        .unwrap();
        match c {
            Command::WeatherQuery {
                horizon, location, ..
            } => {
                assert_eq!(horizon, "today");
                assert_eq!(location.as_deref(), Some("Toodle Bumpf"));
            }
            other => panic!("expected WeatherQuery, got {other:?}"),
        }
    }

    #[test]
    fn play_spotify_freeform_query_parses() {
        let c = tool_call_to_command(&call(
            "play_spotify",
            json!({"query": "blur", "heard_text": "play blur on spotify"}),
        ))
        .unwrap();
        match c {
            Command::PlaySpotify {
                query, heard_text, ..
            } => {
                assert_eq!(query.as_deref(), Some("blur"));
                assert_eq!(heard_text, "play blur on spotify");
            }
            other => panic!("expected PlaySpotify, got {other:?}"),
        }
    }

    #[test]
    fn play_spotify_structured_fields_parse() {
        let c = tool_call_to_command(&call(
            "play_spotify",
            json!({
                "track": "running up that hill",
                "artist": "placebo",
                "heard_text": "play running up that hill by placebo on spotify",
            }),
        ))
        .unwrap();
        match c {
            Command::PlaySpotify {
                track,
                artist,
                query,
                ..
            } => {
                assert_eq!(track.as_deref(), Some("running up that hill"));
                assert_eq!(artist.as_deref(), Some("placebo"));
                assert_eq!(query, None);
            }
            other => panic!("expected PlaySpotify, got {other:?}"),
        }
    }

    #[test]
    fn play_spotify_empty_strings_become_none() {
        let c = tool_call_to_command(&call(
            "play_spotify",
            json!({"query": "", "track": "  ", "heard_text": "hey jarvis play spotify"}),
        ))
        .unwrap();
        match c {
            Command::PlaySpotify { track, query, .. } => {
                assert_eq!(track, None);
                assert_eq!(query, None);
            }
            other => panic!("expected PlaySpotify, got {other:?}"),
        }
    }

    #[test]
    fn missing_item_rejected() {
        let err = tool_call_to_command(&call(
            "add_to_shopping_list",
            json!({"heard_text": "add the shopping list"}),
        ))
        .unwrap_err();
        assert!(err.to_string().contains("item"));
    }

    #[test]
    fn calculate_parses() {
        let c = tool_call_to_command(&call(
            "calculate",
            json!({"expression": "(20/100)*80", "heard_text": "twenty percent of eighty"}),
        ))
        .unwrap();
        match c {
            Command::Calculate {
                ref expression,
                ref heard_text,
            } => {
                assert_eq!(expression, "(20/100)*80");
                assert_eq!(heard_text, "twenty percent of eighty");
            }
            other => panic!("expected Calculate, got {other:?}"),
        }
    }

    #[test]
    fn convert_parses_without_ingredient() {
        let c = tool_call_to_command(&call(
            "convert",
            json!({"value": 500, "from_unit": "ml", "to_unit": "cup", "heard_text": "how many cups in 500 ml"}),
        ))
        .unwrap();
        match c {
            Command::Convert {
                value,
                ref from_unit,
                ref to_unit,
                ingredient,
                ..
            } => {
                assert_eq!(value, 500.0);
                assert_eq!(from_unit, "ml");
                assert_eq!(to_unit, "cup");
                assert_eq!(ingredient, None);
            }
            other => panic!("expected Convert, got {other:?}"),
        }
    }

    #[test]
    fn convert_parses_with_ingredient() {
        let c = tool_call_to_command(&call(
            "convert",
            json!({"value": 1, "from_unit": "cup", "to_unit": "g", "ingredient": "flour", "heard_text": "how many grams in a cup of flour"}),
        ))
        .unwrap();
        match c {
            Command::Convert { ingredient, .. } => {
                assert_eq!(ingredient, Some("flour".to_string()));
            }
            other => panic!("expected Convert, got {other:?}"),
        }
    }

    #[test]
    fn convert_empty_ingredient_becomes_none() {
        for empty in &["", "  "] {
            let c = tool_call_to_command(&call(
                "convert",
                json!({"value": 1, "from_unit": "cup", "to_unit": "ml", "ingredient": empty, "heard_text": "one cup to ml"}),
            ))
            .unwrap();
            match c {
                Command::Convert { ingredient, .. } => {
                    assert_eq!(
                        ingredient, None,
                        "ingredient {:?} should become None",
                        empty
                    );
                }
                other => panic!("expected Convert, got {other:?}"),
            }
        }
    }

    #[test]
    fn calculate_missing_expression_rejected() {
        let err =
            tool_call_to_command(&call("calculate", json!({"heard_text": "what"}))).unwrap_err();
        assert!(
            err.to_string().contains("expression"),
            "error should mention 'expression': {}",
            err
        );
    }

    #[test]
    fn convert_missing_value_rejected() {
        let err = tool_call_to_command(&call(
            "convert",
            json!({"from_unit": "ml", "to_unit": "cup", "heard_text": "how many cups"}),
        ))
        .unwrap_err();
        assert!(
            err.to_string().contains("value"),
            "error should mention 'value': {}",
            err
        );
    }

    #[test]
    fn convert_missing_from_unit_rejected() {
        let err = tool_call_to_command(&call(
            "convert",
            json!({"value": 500, "to_unit": "cup", "heard_text": "how many cups in 500"}),
        ))
        .unwrap_err();
        assert!(
            err.to_string().contains("from_unit"),
            "error should mention 'from_unit': {}",
            err
        );
    }

    #[test]
    fn convert_missing_to_unit_rejected() {
        let err = tool_call_to_command(&call(
            "convert",
            json!({"value": 500, "from_unit": "ml", "heard_text": "convert 500 ml"}),
        ))
        .unwrap_err();
        assert!(
            err.to_string().contains("to_unit"),
            "error should mention 'to_unit': {}",
            err
        );
    }

    #[test]
    fn playback_control_restart_parses() {
        for alias in &["restart", "play_again", "start_over"] {
            let c = tool_call_to_command(&call(
                "playback_control",
                json!({"action": alias, "heard_text": "play that again"}),
            ))
            .unwrap();
            assert!(
                matches!(
                    c,
                    Command::PlaybackControl {
                        action: PlaybackAction::Restart,
                        ..
                    }
                ),
                "alias {:?} did not map to PlaybackAction::Restart",
                alias
            );
        }
    }

    #[test]
    fn playback_control_back_to_live_parses() {
        // Aliases mirror the trigger phrases in PLAYBACK_CONTROL_PROMPT_FRAGMENT
        // ("back to live" / "go live" / "catch up" / "return to live"). parse_action
        // also normalises spaces/hyphens to underscores, so "back to live" lands here too.
        for alias in &["back_to_live", "go_live", "catch_up", "return_to_live"] {
            let c = tool_call_to_command(&call(
                "playback_control",
                json!({"action": alias, "heard_text": "back to live"}),
            ))
            .unwrap();
            assert!(
                matches!(
                    c,
                    Command::PlaybackControl {
                        action: PlaybackAction::BackToLive,
                        ..
                    }
                ),
                "alias {:?} did not map to PlaybackAction::BackToLive",
                alias
            );
        }
    }
}
