use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayLiveRadioArgs {
    pub station: String,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayAudioArgs {
    pub name: String,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchBbcSoundsArgs {
    pub query: String,
    pub heard_text: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackControlRequestAction {
    Pause,
    Resume,
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackControlArgs {
    pub action: PlaybackControlRequestAction,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddToShoppingListArgs {
    pub item: String,
    pub heard_text: String,
}

// voice-timers — atomic timer tools. Gemma converts natural language
// duration phrases ("ten minutes", "twenty-five minute timer") to
// seconds in `duration_secs` / `delta_secs`. The orchestrator dispatches
// directly to TimerService with no further parsing. See
// `openspec/changes/voice-timers/design.md` (Decision 1, revised).

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartTimerArgs {
    pub duration_secs: u64,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PauseTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtendTimerArgs {
    pub delta_secs: u64,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopEverythingArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherQueryArgs {
    pub horizon: String,
    pub heard_text: String,
}

/// All tool definitions, ready to be serialised into the
/// `tools` array of an OpenAI-compat chat request.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        play_live_radio_schema(),
        play_audio_schema(),
        search_bbc_sounds_schema(),
        playback_control_schema(),
        now_playing_schema(),
        add_to_shopping_list_schema(),
        start_timer_schema(),
        cancel_timer_schema(),
        pause_timer_schema(),
        resume_timer_schema(),
        extend_timer_schema(),
        query_timer_schema(),
        stop_everything_schema(),
        weather_query_schema(),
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

fn play_audio_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "play_audio",
            "description": "Play any named BBC radio series, podcast, or on-demand programme \
                            the user asks for by name. Use this for any 'play X' or 'put on X' \
                            request where X is a BBC show, series, or episode — whether it is a \
                            well-known curated series or an obscure one. The name is whatever \
                            the user said; do not correct or normalise it.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "The name of the show, series, or episode as the user said it."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["name", "heard_text"]
            }
        }
    })
}

fn search_bbc_sounds_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "search_bbc_sounds",
            "description": "Search the BBC Sounds catalogue for programmes matching a free-text \
                            query. Use this when the user asks to find something rather than to \
                            play a specific named station or podcast.",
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
                            "pause", "resume", "stop"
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

fn add_to_shopping_list_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "add_to_shopping_list",
            "description": "Add an item to the family shopping list. Use when the user says \
                            'add X to the shopping list' or close variants. The item can be \
                            multiple words (e.g. 'spaghetti and tomatoes'); send it verbatim \
                            without splitting into separate tool calls.",
            "parameters": {
                "type": "object",
                "properties": {
                    "item": {
                        "type": "string",
                        "description": "The shopping-list item, as the user said it (without \
                                        the 'add' verb or 'to the shopping list' suffix)."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["item", "heard_text"]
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

// ---- voice-timers tool schemas -----------------------------------------

fn start_timer_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "start_timer",
            "description": "Start a kitchen-style countdown timer. Use whenever the user says \
                            'set a timer', 'set a N-minute timer', 'start a timer for N minutes', \
                            or close variants. Convert the duration phrase to total seconds — \
                            'one minute' → 60, 'ten minutes' → 600, 'twenty-five minutes' → 1500, \
                            'an hour and a half' → 5400, 'thirty seconds' → 30. ALWAYS produce a \
                            tool call for any timer-set request, even if the duration sounds odd.",
            "parameters": {
                "type": "object",
                "properties": {
                    "duration_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Total duration in seconds, converted from the user's natural \
                                        language phrase."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["duration_secs", "heard_text"]
            }
        }
    })
}

fn cancel_timer_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "cancel_timer",
            "description": "Cancel a running timer. Use for 'cancel the timer', 'cancel timer', \
                            and close variants. ALWAYS requires the explicit object 'timer' from \
                            the user — bare 'cancel' or bare 'stop' are NOT timer commands.",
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

fn pause_timer_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "pause_timer",
            "description": "Pause a running timer (countdown freezes; resume_timer continues from \
                            where it stopped). Use for 'pause the timer' and close variants. \
                            ALWAYS requires the explicit object 'timer' — bare 'pause' is a radio \
                            playback command, NOT a timer command.",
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

fn resume_timer_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "resume_timer",
            "description": "Resume a previously-paused timer. Use for 'resume the timer' and close \
                            variants. ALWAYS requires the explicit object 'timer' — bare 'resume' \
                            is a radio playback command.",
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

fn extend_timer_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "extend_timer",
            "description": "Add time to a running timer. Use for 'add N minutes' / 'add N minutes \
                            to the timer' / 'give it another N minutes' and close variants. Convert \
                            the delta phrase to total seconds (same rules as start_timer).",
            "parameters": {
                "type": "object",
                "properties": {
                    "delta_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Seconds to add to the running timer."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["delta_secs", "heard_text"]
            }
        }
    })
}

fn query_timer_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "query_timer",
            "description": "Report how much time is left on a running timer. Use for 'how long \
                            left', 'how much time is left', 'how much time on the timer', and \
                            close variants.",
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

fn weather_query_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "weather_query",
            "description": "Report the weather forecast for the household's default location. \
                            Use whenever the user asks about the weather, temperature, forecast, \
                            or rain for today, tomorrow, or this week (e.g. 'what's the weather', \
                            'is it going to rain tomorrow', 'what's the forecast for this week', \
                            'how warm is it'). The orchestrator fetches the structured forecast \
                            and produces the spoken response — do not invent numbers.",
            "parameters": {
                "type": "object",
                "properties": {
                    "horizon": {
                        "type": "string",
                        "enum": ["today", "tomorrow", "this_week"],
                        "description": "Which forecast window the user asked for. Default to \
                                        'today' when the user doesn't specify a horizon."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["horizon", "heard_text"]
            }
        }
    })
}

fn stop_everything_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "stop_everything",
            "description": "Panic verb — stop ALL audio AND cancel any running timer. Use ONLY for \
                            literal 'stop everything' / 'shut up' / 'cancel everything'. Do NOT \
                            use this for bare 'stop' (that is playback_control(stop)) or for \
                            'cancel the timer' (that is cancel_timer).",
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

#[cfg(test)]
mod tests {
    use super::tool_definitions;

    #[test]
    fn tool_names_match_contract() {
        let names: Vec<_> = tool_definitions()
            .into_iter()
            .map(|tool| {
                tool["function"]["name"]
                    .as_str()
                    .expect("tool name should be a string")
                    .to_string()
            })
            .collect();

        assert_eq!(
            names,
            vec![
                "play_live_radio",
                "play_audio",
                "search_bbc_sounds",
                "playback_control",
                "now_playing",
                "add_to_shopping_list",
                "start_timer",
                "cancel_timer",
                "pause_timer",
                "resume_timer",
                "extend_timer",
                "query_timer",
                "stop_everything",
                "weather_query",
            ]
        );
    }
}
