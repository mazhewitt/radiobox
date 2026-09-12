//! The BBC tool JSON schemas (`play_live_radio`, `play_audio`,
//! `list_episodes`, `search_bbc_sounds`).
//!
//! Split out of [`crate::skill_prompts`] (shrink-on-touch), which keeps the
//! prompt prose. Re-exported from there, so every existing
//! `skill_prompts::bbc_tools` call site is unchanged.

use serde_json::{json, Value};

pub fn bbc_tools() -> Vec<Value> {
    vec![
        play_live_radio_schema(),
        play_audio_schema(),
        list_episodes_schema(),
        search_bbc_sounds_schema(),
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
                    "episode": {
                        "type": "string",
                        "description": "Which episode of the programme to play, when the \
                                        user names a position, a date, or a topic phrase \
                                        alongside it (such as 'about card shuffles'). Set \
                                        the selector token VERBATIM, stripped of the filler \
                                        words 'the', 'episode' and 'one'. Examples: 'play \
                                        the previous More or Less' → name='More or Less', \
                                        episode='previous'; 'play last Saturday\'s More or \
                                        Less' → name='More or Less', episode='last \
                                        saturday'; 'play More or Less from yesterday' → \
                                        name='More or Less', episode='yesterday'; 'play \
                                        the More or Less about card shuffles' → \
                                        name='More or Less', episode='about card \
                                        shuffles'. Leave the programme name out of \
                                        `episode` and copy a topic phrase verbatim. Leave \
                                        UNSET for a plain programme request ('play More or \
                                        Less')."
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

fn list_episodes_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "list_episodes",
            "description": "List the newest episodes of a BBC programme the listener has not \
                            heard yet — use for 'what other X episodes are there', 'what X \
                            episodes haven\'t I heard'. Never plays anything.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "The name of the programme as the user said it."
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
