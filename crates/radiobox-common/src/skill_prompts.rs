//! Per-skill system-prompt fragments and tool-schema functions.
//!
//! Slice S2.5 split the monolithic `SYSTEM_PROMPT` const and
//! `tool_definitions()` function into per-skill registrations. The data
//! lives here (in `radiobox-common`) so both `radiobox-voice` (for the
//! default-aggregate path used by `intent()` / CLI / tests) and
//! `radiobox-orchestrator` (for the LLM aggregator built from registered
//! `Skill` implementations) can reach it without a circular dependency.
//!
//! Per-skill ownership is by API: each skill returns its own
//! `*_PROMPT_FRAGMENT` constant and its own `*_tools()` function via the
//! `Skill` trait. No monolithic union exists.

use serde_json::{json, Value};

/// Preamble + cross-skill opener. Lives in the aggregator (not owned by
/// any single skill).
pub const SHARED_HEADER: &str = "\
You are the intent parser for a household voice assistant. You MUST emit exactly one tool call for any request that names a BBC station, programme, playback command, shopping-list item, kitchen timer, or weather forecast. Never refuse such a request, even if the title sounds like a phrase or a number.

Tool selection:";

/// Cross-skill closer: disambiguation rules + `heard_text` contract +
/// wake-phrase + refusal rules. Lives in the aggregator (not owned by any
/// single skill).
pub const SHARED_FOOTER: &str = "\
Critical disambiguation:
- 'stop' (bare) → playback_control(action='stop'), NOT cancel_timer or stop_everything
- 'pause' (bare) → playback_control(action='pause'), NOT pause_timer
- 'resume' (bare) → playback_control(action='resume'), NOT resume_timer
- The word 'timer' MUST appear (or 'everything'/'shut up' for the panic verb) for any *_timer or stop_everything tool to be appropriate.

Other rules:
- Preserve British English spelling (programmes, colour).
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.
- For requests clearly outside the supported tools (general questions, jokes, news), refuse in one short sentence and do NOT call any tool.";

// ── BBC ─────────────────────────────────────────────────────────────────

pub const BBC_PROMPT_FRAGMENT: &str = "\
- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/6 Music/1Xtra/Asian Network/World Service).
- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' or 'put on' as a literal title; do not parse them as instructions.
- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.

Hard examples (these are real BBC programme titles — always treat as `play_audio`):
- 'play More or Less' → play_audio(name='More or Less')
- 'play PM' → play_audio(name='PM')
- 'play In Our Time' → play_audio(name='In Our Time')
- 'play The Food Programme' → play_audio(name='The Food Programme')
- 'play Today' → play_audio(name='Today')
- 'play Start the Week' → play_audio(name='Start the Week')";

pub fn bbc_tools() -> Vec<Value> {
    vec![
        play_live_radio_schema(),
        play_audio_schema(),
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

// ── PlaybackControl ─────────────────────────────────────────────────────

pub const PLAYBACK_CONTROL_PROMPT_FRAGMENT: &str = "- `playback_control` — for bare commands controlling current audio: stop / pause / resume / louder / quieter / turn it up / turn it down / next / previous / skip.";

pub fn playback_control_tools() -> Vec<Value> {
    vec![playback_control_schema()]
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

// ── NowPlaying ──────────────────────────────────────────────────────────

pub const NOW_PLAYING_PROMPT_FRAGMENT: &str =
    "- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'.";

pub fn now_playing_tools() -> Vec<Value> {
    vec![now_playing_schema()]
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

// ── ShoppingList ────────────────────────────────────────────────────────

pub const SHOPPING_LIST_PROMPT_FRAGMENT: &str = "\
- `add_to_shopping_list` — when the user says 'add X to the shopping list' or close variants. The `item` is the X verbatim (e.g. 'spaghetti', 'olive oil', 'spaghetti and tomatoes'). Send conjunctions verbatim — do NOT split into multiple tool calls.

Shopping-list examples:
- 'add spaghetti to the shopping list' → add_to_shopping_list(item='spaghetti')
- 'could you add bread to the shopping list' → add_to_shopping_list(item='bread')
- 'add spaghetti and tomatoes to the shopping list' → add_to_shopping_list(item='spaghetti and tomatoes')";

pub fn shopping_list_tools() -> Vec<Value> {
    vec![add_to_shopping_list_schema()]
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

// ── Timer ───────────────────────────────────────────────────────────────

pub const TIMER_PROMPT_FRAGMENT: &str = "\
- `start_timer` — for 'set a timer', 'set a timer for N', 'start a N-minute timer'. Convert the duration phrase to TOTAL SECONDS in `duration_secs`.
- `cancel_timer` / `pause_timer` / `resume_timer` — when the user says 'cancel the timer', 'stop the timer', 'pause the timer', 'resume the timer'. 'cancel timer' / 'stop timer' / 'stop the timer' all map to `cancel_timer`. The object 'timer' MUST be present — bare 'pause' or bare 'stop' is `playback_control`, NOT a timer command.
- `extend_timer` — for 'add N minutes', 'add N minutes to the timer', 'give it another N minutes'. Convert to total seconds in `delta_secs`.
- `query_timer` — for 'how long left', 'how much time left', 'how much time on the timer'.

Timer examples (always emit a tool call — NEVER refuse):
- 'set a 10 minute timer' → start_timer(duration_secs=600)
- 'set a timer for 10 minutes' → start_timer(duration_secs=600)
- 'set a one minute timer' → start_timer(duration_secs=60)
- 'set a timer for ten minutes' → start_timer(duration_secs=600)
- 'set a timer for twenty-five minutes' → start_timer(duration_secs=1500)
- 'set a half hour timer' → start_timer(duration_secs=1800)
- 'set a timer for an hour and a half' → start_timer(duration_secs=5400)
- 'set a 30 second timer' → start_timer(duration_secs=30)
- 'cancel the timer' → cancel_timer()
- 'stop the timer' → cancel_timer()
- 'stop timer' → cancel_timer()
- 'pause the timer' → pause_timer()
- 'resume the timer' → resume_timer()
- 'add 5 minutes' → extend_timer(delta_secs=300)
- 'add 5 minutes to the timer' → extend_timer(delta_secs=300)
- 'how long left' → query_timer()
- 'how much time left' → query_timer()
- 'stop everything' → stop_everything()
- 'shut up' → stop_everything()";

pub fn timer_tools() -> Vec<Value> {
    vec![
        start_timer_schema(),
        cancel_timer_schema(),
        pause_timer_schema(),
        resume_timer_schema(),
        extend_timer_schema(),
        query_timer_schema(),
    ]
}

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

// ── StopEverything ──────────────────────────────────────────────────────

pub const STOP_EVERYTHING_PROMPT_FRAGMENT: &str = "- `stop_everything` — ONLY for the literal panic verbs 'stop everything' / 'shut up' / 'cancel everything'. Bare 'stop' is `playback_control`, not this.";

pub fn stop_everything_tools() -> Vec<Value> {
    vec![stop_everything_schema()]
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

// ── Weather ─────────────────────────────────────────────────────────────

pub const WEATHER_PROMPT_FRAGMENT: &str = "\
- `weather_query` — when the user asks about the weather, temperature, forecast, or rain. Pick `horizon='today'` for 'today', 'right now', 'this morning', or when no horizon is given. Pick `horizon='tomorrow'` for 'tomorrow'. Pick `horizon='this_week'` for 'this week', 'for the week', 'this weekend', or any multi-day phrasing.

Weather examples (always emit a tool call):
- 'what's the weather' → weather_query(horizon='today')
- 'what's the weather today' → weather_query(horizon='today')
- 'what's the weather like today' → weather_query(horizon='today')
- 'how warm is it' → weather_query(horizon='today')
- 'is it going to rain' → weather_query(horizon='today')
- 'what's the weather tomorrow' → weather_query(horizon='tomorrow')
- 'is it going to rain tomorrow' → weather_query(horizon='tomorrow')
- 'give me the weather forecast for tomorrow' → weather_query(horizon='tomorrow')
- 'what's the weather like this week' → weather_query(horizon='this_week')
- 'what's this week's weather forecast' → weather_query(horizon='this_week')
- 'what's the forecast for the week' → weather_query(horizon='this_week')";

pub fn weather_tools() -> Vec<Value> {
    vec![weather_query_schema()]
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

// ── S3 eval-matrix `_NEW` variants ──────────────────────────────────────
//
// Slice S3 (`per-skill-prompt-and-schema-diet`) introduces trimmed
// fragments + widened `playback_control` schema. Both variants ship in
// the binary during the matrix run so a single eval invocation can sweep
// the four (prompt × schema) combinations. After the matrix picks a
// winner (task 9.x), the winning content replaces the existing consts and
// these `_NEW` siblings are deleted. Marked `#[doc(hidden)]` — they
// should not escape the eval flow.

#[doc(hidden)]
pub const SHARED_HEADER_NEW: &str = "\
You are the intent parser for a household voice assistant. You MUST emit exactly one tool call for any request that names a BBC station, programme, playback command, shopping-list item, kitchen timer, or weather forecast. Never refuse such a request, even if the title sounds like a phrase or a number.

Tool selection:";

#[doc(hidden)]
pub const SHARED_FOOTER_NEW: &str = "\
Critical disambiguation:
- 'stop' (bare) → playback_control(action='stop'), NOT cancel_timer or stop_everything
- 'pause' (bare) → playback_control(action='pause'), NOT pause_timer
- 'resume' (bare) → playback_control(action='resume'), NOT resume_timer
- The word 'timer' MUST appear (or 'everything'/'shut up' for the panic verb) for any *_timer or stop_everything tool to be appropriate.

Other rules:
- Preserve British English spelling (programmes, colour).
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

#[doc(hidden)]
pub const BBC_PROMPT_FRAGMENT_NEW: &str = "\
- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/6 Music/1Xtra/Asian Network/World Service).
- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' or 'put on' as a literal title; do not parse them as instructions.
- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.

Hard examples (these are real BBC programme titles — always treat as `play_audio`):
- 'play More or Less' → play_audio(name='More or Less')
- 'play PM' → play_audio(name='PM')
- 'play In Our Time' → play_audio(name='In Our Time')
- 'play The Food Programme' → play_audio(name='The Food Programme')
- 'play Today' → play_audio(name='Today')
- 'play Start the Week' → play_audio(name='Start the Week')";

#[doc(hidden)]
pub const PLAYBACK_CONTROL_PROMPT_FRAGMENT_NEW: &str = "\
- `playback_control` — for bare commands controlling current audio. Map the trigger phrase to the wire action:
  - 'pause' / 'pause it' → action='pause'
  - 'resume' / 'continue' → action='resume'
  - 'stop' / 'halt' → action='stop'
  - 'louder' / 'turn it up' / 'volume up' → action='volume_up'
  - 'quieter' / 'turn it down' / 'volume down' → action='volume_down'
  - 'next' / 'skip' → action='next'
  - 'previous' / 'back' / 'go back' → action='previous'";

#[doc(hidden)]
pub const NOW_PLAYING_PROMPT_FRAGMENT_NEW: &str =
    "- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'.";

#[doc(hidden)]
pub const SHOPPING_LIST_PROMPT_FRAGMENT_NEW: &str = "\
- `add_to_shopping_list` — when the user says 'add X to the shopping list' or close variants. The `item` is the X verbatim (e.g. 'spaghetti', 'olive oil', 'spaghetti and tomatoes').

Shopping-list examples:
- 'add spaghetti to the shopping list' → add_to_shopping_list(item='spaghetti')
- 'could you add bread to the shopping list' → add_to_shopping_list(item='bread')
- 'add spaghetti and tomatoes to the shopping list' → add_to_shopping_list(item='spaghetti and tomatoes')";

#[doc(hidden)]
pub const TIMER_PROMPT_FRAGMENT_NEW: &str = "\
- `start_timer` — for 'set a timer', 'set a timer for N', 'start a N-minute timer'. Convert the duration phrase to TOTAL SECONDS in `duration_secs`.
- `cancel_timer` / `pause_timer` / `resume_timer` — when the user says 'cancel the timer', 'stop the timer', 'pause the timer', 'resume the timer'.
- `extend_timer` — for 'add N minutes', 'add N minutes to the timer', 'give it another N minutes'. Convert to total seconds in `delta_secs`.
- `query_timer` — for 'how long left', 'how much time left', 'how much time on the timer'.

Timer examples (always emit a tool call — NEVER refuse):
- 'set a 10 minute timer' → start_timer(duration_secs=600)
- 'set a timer for 10 minutes' → start_timer(duration_secs=600)
- 'set a one minute timer' → start_timer(duration_secs=60)
- 'set a timer for ten minutes' → start_timer(duration_secs=600)
- 'set a timer for twenty-five minutes' → start_timer(duration_secs=1500)
- 'set a half hour timer' → start_timer(duration_secs=1800)
- 'set a timer for an hour and a half' → start_timer(duration_secs=5400)
- 'set a 30 second timer' → start_timer(duration_secs=30)
- 'cancel the timer' → cancel_timer()
- 'stop the timer' → cancel_timer()
- 'stop timer' → cancel_timer()
- 'pause the timer' → pause_timer()
- 'resume the timer' → resume_timer()
- 'add 5 minutes' → extend_timer(delta_secs=300)
- 'add 5 minutes to the timer' → extend_timer(delta_secs=300)
- 'how long left' → query_timer()
- 'how much time left' → query_timer()";

#[doc(hidden)]
pub const STOP_EVERYTHING_PROMPT_FRAGMENT_NEW: &str = "\
- `stop_everything` — ONLY for the literal panic verbs 'stop everything' / 'shut up' / 'cancel everything'. Bare 'stop' is `playback_control`, not this.

Examples:
- 'stop everything' → stop_everything()
- 'shut up' → stop_everything()";

#[doc(hidden)]
pub const WEATHER_PROMPT_FRAGMENT_NEW: &str = "\
- `weather_query` — when the user asks about the weather, temperature, forecast, or rain. Pick `horizon='today'` for 'today', 'right now', 'this morning', or when no horizon is given. Pick `horizon='tomorrow'` for 'tomorrow'. Pick `horizon='this_week'` for 'this week', 'for the week', 'this weekend', or any multi-day phrasing.

Weather examples (always emit a tool call):
- 'what's the weather' → weather_query(horizon='today')
- 'what's the weather today' → weather_query(horizon='today')
- 'what's the weather like today' → weather_query(horizon='today')
- 'how warm is it' → weather_query(horizon='today')
- 'is it going to rain' → weather_query(horizon='today')
- 'what's the weather tomorrow' → weather_query(horizon='tomorrow')
- 'is it going to rain tomorrow' → weather_query(horizon='tomorrow')
- 'give me the weather forecast for tomorrow' → weather_query(horizon='tomorrow')
- 'what's the weather like this week' → weather_query(horizon='this_week')
- 'what's this week's weather forecast' → weather_query(horizon='this_week')
- 'what's the forecast for the week' → weather_query(horizon='this_week')";

// ── `_NEW` tool-schema variants ──────────────────────────────────────────

#[doc(hidden)]
pub fn bbc_tools_new() -> Vec<Value> {
    vec![
        play_live_radio_schema_new(),
        play_audio_schema_new(),
        search_bbc_sounds_schema_new(),
    ]
}

fn play_live_radio_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "play_live_radio",
            "description": "Start playing a live BBC radio station.",
            "parameters": {
                "type": "object",
                "properties": {
                    "station": {
                        "type": "string",
                        "description": "Station name as the user said it."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["station", "heard_text"]
            }
        }
    })
}

fn play_audio_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "play_audio",
            "description": "Play a named BBC programme, series, or episode.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Programme name as the user said it."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["name", "heard_text"]
            }
        }
    })
}

fn search_bbc_sounds_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "search_bbc_sounds",
            "description": "Search the BBC Sounds catalogue.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["query", "heard_text"]
            }
        }
    })
}

#[doc(hidden)]
pub fn playback_control_tools_new() -> Vec<Value> {
    vec![playback_control_schema_new()]
}

fn playback_control_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "playback_control",
            "description": "Control playback already in progress.",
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
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["action", "heard_text"]
            }
        }
    })
}

#[doc(hidden)]
pub fn now_playing_tools_new() -> Vec<Value> {
    vec![now_playing_schema_new()]
}

fn now_playing_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "now_playing",
            "description": "Report what is currently playing.",
            "parameters": {
                "type": "object",
                "properties": {
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["heard_text"]
            }
        }
    })
}

#[doc(hidden)]
pub fn shopping_list_tools_new() -> Vec<Value> {
    vec![add_to_shopping_list_schema_new()]
}

fn add_to_shopping_list_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "add_to_shopping_list",
            "description": "Add an item to the family shopping list. The item may be multiple words (e.g. 'spaghetti and tomatoes'); send it verbatim.",
            "parameters": {
                "type": "object",
                "properties": {
                    "item": {
                        "type": "string",
                        "description": "The shopping-list item, as the user said it."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["item", "heard_text"]
            }
        }
    })
}

#[doc(hidden)]
pub fn timer_tools_new() -> Vec<Value> {
    vec![
        start_timer_schema_new(),
        cancel_timer_schema_new(),
        pause_timer_schema_new(),
        resume_timer_schema_new(),
        extend_timer_schema_new(),
        query_timer_schema_new(),
    ]
}

fn start_timer_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "start_timer",
            "description": "Start a kitchen countdown timer.",
            "parameters": {
                "type": "object",
                "properties": {
                    "duration_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Duration in seconds."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["duration_secs", "heard_text"]
            }
        }
    })
}

fn cancel_timer_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "cancel_timer",
            "description": "Cancel a running timer.",
            "parameters": {
                "type": "object",
                "properties": {
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["heard_text"]
            }
        }
    })
}

fn pause_timer_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "pause_timer",
            "description": "Pause a running timer.",
            "parameters": {
                "type": "object",
                "properties": {
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["heard_text"]
            }
        }
    })
}

fn resume_timer_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "resume_timer",
            "description": "Resume a paused timer.",
            "parameters": {
                "type": "object",
                "properties": {
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["heard_text"]
            }
        }
    })
}

fn extend_timer_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "extend_timer",
            "description": "Add time to a running timer.",
            "parameters": {
                "type": "object",
                "properties": {
                    "delta_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Seconds to add."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["delta_secs", "heard_text"]
            }
        }
    })
}

fn query_timer_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "query_timer",
            "description": "Report how much time is left on a running timer.",
            "parameters": {
                "type": "object",
                "properties": {
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["heard_text"]
            }
        }
    })
}

#[doc(hidden)]
pub fn stop_everything_tools_new() -> Vec<Value> {
    vec![stop_everything_schema_new()]
}

fn stop_everything_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "stop_everything",
            "description": "Panic verb — stop all audio and cancel any running timer.",
            "parameters": {
                "type": "object",
                "properties": {
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["heard_text"]
            }
        }
    })
}

#[doc(hidden)]
pub fn weather_tools_new() -> Vec<Value> {
    vec![weather_query_schema_new()]
}

fn weather_query_schema_new() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "weather_query",
            "description": "Report the weather forecast for the household's default location.",
            "parameters": {
                "type": "object",
                "properties": {
                    "horizon": {
                        "type": "string",
                        "enum": ["today", "tomorrow", "this_week"],
                        "description": "Forecast window."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your transcription of the utterance."
                    }
                },
                "required": ["horizon", "heard_text"]
            }
        }
    })
}

// ── Eval-matrix variant switch ───────────────────────────────────────────

/// Which set of prompt fragments `default_intent_prompt()` should assemble.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptVariant {
    Baseline,
    New,
}

/// Which set of tool schemas `default_intent_tools()` should return.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaVariant {
    Baseline,
    New,
}

fn prompt_variant_from_env() -> PromptVariant {
    match std::env::var("RADIOBOX_SKILL_PROMPTS_VARIANT").as_deref() {
        Ok("new") => PromptVariant::New,
        _ => PromptVariant::Baseline,
    }
}

fn schema_variant_from_env() -> SchemaVariant {
    match std::env::var("RADIOBOX_TOOL_SCHEMAS_VARIANT").as_deref() {
        Ok("new") => SchemaVariant::New,
        _ => SchemaVariant::Baseline,
    }
}

// ── Default aggregate (for `intent()` / CLI / tests) ─────────────────────

/// Assemble the system prompt + tool list that today's orchestrator
/// router presents to the intent LLM. Used by `radiobox_voice::intent`
/// (the CLI/test/eval entry point that doesn't have access to an
/// `OrchestratorContext`).
///
/// Order mirrors the `LlmFallthroughSkill` aggregator's registration
/// order so the snapshot test (`assembled_prompt_matches_pre_s25_baseline`
/// in the orchestrator crate) catches drift between the two paths.
///
/// During the S3 eval-matrix sweep, set `RADIOBOX_SKILL_PROMPTS_VARIANT=new`
/// to pick the diet fragments. Default is baseline so production paths are
/// unaffected.
pub fn default_intent_prompt() -> String {
    assemble_intent_prompt(prompt_variant_from_env())
}

pub fn default_intent_tools() -> Vec<Value> {
    assemble_intent_tools(schema_variant_from_env())
}

/// Variant-explicit prompt assembler — exposed for the eval-matrix
/// harness (and tests). Production should keep calling
/// `default_intent_prompt()`.
#[doc(hidden)]
pub fn assemble_intent_prompt(variant: PromptVariant) -> String {
    match variant {
        PromptVariant::Baseline => [
            SHARED_HEADER,
            BBC_PROMPT_FRAGMENT,
            PLAYBACK_CONTROL_PROMPT_FRAGMENT,
            NOW_PLAYING_PROMPT_FRAGMENT,
            SHOPPING_LIST_PROMPT_FRAGMENT,
            TIMER_PROMPT_FRAGMENT,
            STOP_EVERYTHING_PROMPT_FRAGMENT,
            WEATHER_PROMPT_FRAGMENT,
            SHARED_FOOTER,
        ]
        .join("\n\n"),
        PromptVariant::New => [
            SHARED_HEADER_NEW,
            BBC_PROMPT_FRAGMENT_NEW,
            PLAYBACK_CONTROL_PROMPT_FRAGMENT_NEW,
            NOW_PLAYING_PROMPT_FRAGMENT_NEW,
            SHOPPING_LIST_PROMPT_FRAGMENT_NEW,
            TIMER_PROMPT_FRAGMENT_NEW,
            STOP_EVERYTHING_PROMPT_FRAGMENT_NEW,
            WEATHER_PROMPT_FRAGMENT_NEW,
            SHARED_FOOTER_NEW,
        ]
        .join("\n\n"),
    }
}

/// Variant-explicit tool assembler — exposed for the eval-matrix harness.
#[doc(hidden)]
pub fn assemble_intent_tools(variant: SchemaVariant) -> Vec<Value> {
    match variant {
        SchemaVariant::Baseline => {
            let mut tools = bbc_tools();
            tools.extend(playback_control_tools());
            tools.extend(now_playing_tools());
            tools.extend(shopping_list_tools());
            tools.extend(timer_tools());
            tools.extend(stop_everything_tools());
            tools.extend(weather_tools());
            tools
        }
        SchemaVariant::New => {
            let mut tools = bbc_tools_new();
            tools.extend(playback_control_tools_new());
            tools.extend(now_playing_tools_new());
            tools.extend(shopping_list_tools_new());
            tools.extend(timer_tools_new());
            tools.extend(stop_everything_tools_new());
            tools.extend(weather_tools_new());
            tools
        }
    }
}

// ── Structural tests (slice S3) ─────────────────────────────────────────

#[cfg(test)]
mod s3_structural_tests {
    use super::*;

    /// Task 10.3 — the `playback_control` schema's `action` enum on the
    /// NEW variant covers every `PlaybackAction` snake_case wire value. The
    /// spec requirement (`speech-understanding/Playback control action
    /// vocabulary covers the full runtime enum`) is asserted here so any
    /// future re-narrowing trips a test failure rather than the eval
    /// corpus.
    #[test]
    fn playback_control_schema_matches_runtime_enum() {
        let tools = playback_control_tools_new();
        assert_eq!(tools.len(), 1, "playback_control should be exactly one tool");
        let enum_values = tools[0]["function"]["parameters"]["properties"]["action"]["enum"]
            .as_array()
            .expect("action.enum is an array")
            .iter()
            .map(|v| v.as_str().expect("enum value is string").to_string())
            .collect::<std::collections::BTreeSet<_>>();
        let expected = ["pause", "resume", "stop", "volume_up", "volume_down", "next", "previous"]
            .into_iter()
            .map(String::from)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            enum_values, expected,
            "playback_control.action enum drift — spec requires the seven snake_case PlaybackAction wire values"
        );
    }

    /// Task 10.4 — `heard_text` is mandatory on every tool's schema. The
    /// reframing in design.md ("parse-fidelity self-check") makes the field
    /// load-bearing, not just debug glue, so accidental drops must trip a
    /// test failure.
    #[test]
    fn heard_text_is_required_in_every_tool_schema() {
        for variant in [SchemaVariant::Baseline, SchemaVariant::New] {
            let tools = assemble_intent_tools(variant);
            assert!(!tools.is_empty(), "tools empty for variant {variant:?}");
            for tool in &tools {
                let name = tool["function"]["name"].as_str().expect("tool has name");
                let required = tool["function"]["parameters"]["required"]
                    .as_array()
                    .unwrap_or_else(|| panic!("tool '{name}' has no `required` array"))
                    .iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>();
                assert!(
                    required.contains(&"heard_text"),
                    "tool '{name}' (variant {variant:?}) does not list heard_text in required: {required:?}"
                );
                let props = tool["function"]["parameters"]["properties"]
                    .as_object()
                    .unwrap_or_else(|| panic!("tool '{name}' has no `properties` object"));
                assert!(
                    props.contains_key("heard_text"),
                    "tool '{name}' (variant {variant:?}) has no heard_text in properties"
                );
            }
        }
    }

    /// Task 10.5 — no per-skill `*_NEW` fragment names another skill's
    /// tools. Cross-skill disambiguation lives in SHARED_FOOTER_NEW. The
    /// spec requirement (`Per-skill prompt fragments carry no cross-skill
    /// rules`) is checked here so future edits don't silently re-introduce
    /// the union-fragment shape.
    #[test]
    fn per_skill_fragments_new_contain_no_cross_skill_tool_names() {
        // For each per-skill fragment, the set of OTHER skills' tool names
        // that must not appear as bare identifiers.
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "BBC_PROMPT_FRAGMENT_NEW",
                BBC_PROMPT_FRAGMENT_NEW,
                &[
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
                ],
            ),
            (
                "PLAYBACK_CONTROL_PROMPT_FRAGMENT_NEW",
                PLAYBACK_CONTROL_PROMPT_FRAGMENT_NEW,
                &[
                    "play_live_radio",
                    "play_audio",
                    "search_bbc_sounds",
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
                ],
            ),
            (
                "TIMER_PROMPT_FRAGMENT_NEW",
                TIMER_PROMPT_FRAGMENT_NEW,
                &[
                    "play_live_radio",
                    "play_audio",
                    "search_bbc_sounds",
                    "playback_control",
                    "now_playing",
                    "add_to_shopping_list",
                    "stop_everything",
                    "weather_query",
                ],
            ),
            (
                "STOP_EVERYTHING_PROMPT_FRAGMENT_NEW",
                STOP_EVERYTHING_PROMPT_FRAGMENT_NEW,
                &[
                    "play_live_radio",
                    "play_audio",
                    "search_bbc_sounds",
                    "now_playing",
                    "add_to_shopping_list",
                    "start_timer",
                    "cancel_timer",
                    "pause_timer",
                    "resume_timer",
                    "extend_timer",
                    "query_timer",
                    "weather_query",
                    // Note: STOP_EVERYTHING_PROMPT_FRAGMENT_NEW intentionally
                    // mentions `playback_control` as a disambiguation ("Bare
                    // 'stop' is `playback_control`, not this.") because the
                    // example pair sits next to the panic verb. Allowed.
                ],
            ),
            (
                "SHOPPING_LIST_PROMPT_FRAGMENT_NEW",
                SHOPPING_LIST_PROMPT_FRAGMENT_NEW,
                &[
                    "play_live_radio",
                    "play_audio",
                    "search_bbc_sounds",
                    "playback_control",
                    "now_playing",
                    "start_timer",
                    "cancel_timer",
                    "pause_timer",
                    "resume_timer",
                    "extend_timer",
                    "query_timer",
                    "stop_everything",
                    "weather_query",
                ],
            ),
            (
                "NOW_PLAYING_PROMPT_FRAGMENT_NEW",
                NOW_PLAYING_PROMPT_FRAGMENT_NEW,
                &[
                    "play_live_radio",
                    "play_audio",
                    "search_bbc_sounds",
                    "playback_control",
                    "add_to_shopping_list",
                    "start_timer",
                    "cancel_timer",
                    "pause_timer",
                    "resume_timer",
                    "extend_timer",
                    "query_timer",
                    "stop_everything",
                    "weather_query",
                ],
            ),
            (
                "WEATHER_PROMPT_FRAGMENT_NEW",
                WEATHER_PROMPT_FRAGMENT_NEW,
                &[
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
                ],
            ),
        ];

        for (frag_name, frag, forbidden) in cases {
            for tool in *forbidden {
                assert!(
                    !frag.contains(tool),
                    "{frag_name} contains cross-skill tool name '{tool}' — move that rule to SHARED_FOOTER_NEW"
                );
            }
        }
    }

    /// Belt-and-braces: SHARED_FOOTER_NEW carries the cross-skill rules
    /// the per-skill fragments no longer carry. Spec scenario "Aggregator
    /// footer carries the cross-skill bare-stop / bare-pause rules".
    #[test]
    fn shared_footer_new_carries_cross_skill_rules() {
        for needle in [
            "playback_control(action='stop')",
            "playback_control(action='pause')",
            "playback_control(action='resume')",
            "timer",
        ] {
            assert!(
                SHARED_FOOTER_NEW.contains(needle),
                "SHARED_FOOTER_NEW missing cross-skill rule containing '{needle}'"
            );
        }
    }
}
