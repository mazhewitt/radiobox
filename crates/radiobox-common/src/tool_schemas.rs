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
            ]
        );
    }
}
