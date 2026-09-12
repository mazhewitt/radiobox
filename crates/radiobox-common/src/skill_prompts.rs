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
You are the intent parser for a household voice assistant. You MUST emit exactly one tool call for any request that names a BBC station, programme, playback command, shopping-list item, kitchen timer, or weather forecast, and for any question about what is currently playing. Never refuse such a request, even if the title sounds like a phrase or a number.

Tool selection:";

/// Cross-skill closer: disambiguation rules + `heard_text` contract +
/// wake-phrase. Lives in the aggregator (not owned by any single skill).
/// The refuse-on-out-of-scope rule was removed in slice S3 (linked to the
/// silent prose-refusal failure mode); wakeword satellite suppression
/// handles the user-facing case.
pub const SHARED_FOOTER: &str = "\
Critical disambiguation:
- 'stop' (bare) → playback_control(action='stop'), NOT cancel_timer or stop_everything
- 'pause' (bare) → playback_control(action='pause'), NOT pause_timer
- 'resume' (bare) → playback_control(action='resume'), NOT resume_timer
- The word 'timer' MUST appear (or 'everything'/'shut up' for the panic verb) for any *_timer or stop_everything tool to be appropriate.

Other rules:
- Preserve British English spelling (programmes, colour).
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

// ── BBC ─────────────────────────────────────────────────────────────────

/// The BBC episode-selector extraction rule (bbc-episode-stepping D5).
/// Stated once here and textually included by BOTH [`BBC_PROMPT_FRAGMENT`]
/// (aggregator) and [`BBC_SCOPED_SYSTEM_PROMPT`] (scoped BBC call) so the
/// two cannot drift. A macro rather than a plain `const` because `concat!`
/// only accepts literals.
macro_rules! bbc_episode_rule {
    () => {
        "Episode selector: when the user names WHICH episode of a programme to play \
— a position ('previous', 'next', 'the one before') or a relative date ('yesterday', \
'Monday', 'last Saturday') — set `episode` to that selector token VERBATIM, stripped of \
the filler words 'the', 'episode' and 'one', and leave those selector words OUT of `name`. \
Examples: 'play the previous More or Less' → name='More or Less', episode='previous'; \
'play last Saturday's More or Less' → name='More or Less', episode='last saturday'; \
'play More or Less from yesterday' → name='More or Less', episode='yesterday'. \
Leave `episode` UNSET for a plain programme request ('play More or Less')."
    };
}

pub const BBC_EPISODE_RULE: &str = bbc_episode_rule!();

pub const BBC_PROMPT_FRAGMENT: &str = concat!(
    "\
- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/6 Music/1Xtra/Asian Network/World Service).
- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' or 'put on' as a literal title; do not parse them as instructions.
- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.

Hard examples (these are real BBC programme titles — always treat as `play_audio`):
- 'play More or Less' → play_audio(name='More or Less')
- 'play PM' → play_audio(name='PM')
- 'play In Our Time' → play_audio(name='In Our Time')
- 'play The Food Programme' → play_audio(name='The Food Programme')
- 'play Today' → play_audio(name='Today')
- 'play Start the Week' → play_audio(name='Start the Week')
- 'play the news and weather' → play_audio(name='news and weather') — treat a bulletin-style phrase as a literal playable title

",
    bbc_episode_rule!()
);

/// Scoped LLM-call system prompt for BbcSkill: universal preamble plus
/// the per-tool guidance from `BBC_PROMPT_FRAGMENT`. The "Hard examples"
/// few-shots stay — they describe how to parse BBC's own utterances
/// ('play PM' → play_audio, not playback_control), and S3 evidence
/// (gemma4:e4b is phrasing-sensitive on short titles) shows they are
/// load-bearing. Cross-skill rules (bare-stop, "timer keyword required")
/// are absent — the scoped tool list does not include the tools they
/// disambiguate against.
pub const BBC_SCOPED_SYSTEM_PROMPT: &str = concat!(
    "\
You are the BBC-content intent parser for a household voice assistant. The user wants to play, search, or hear something on BBC radio. Emit exactly one tool call from this set: `play_live_radio`, `play_audio`, `search_bbc_sounds`.

- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/6 Music/1Xtra/Asian Network/World Service).
- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' or 'put on' as a literal title; do not parse them as instructions.
- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.

CRITICAL — copy the title verbatim: set `name` to the user's exact words after 'play' or 'put on', transcribed as heard. Never replace them with a different, better-known, or 'corrected' programme title. If the words resemble a famous programme but are not identical, still copy what was actually said — do NOT substitute the famous one.

Hard examples (these are real BBC programme titles — always treat as `play_audio`):
- 'play More or Less' → play_audio(name='More or Less')
- 'play PM' → play_audio(name='PM')
- 'play In Our Time' → play_audio(name='In Our Time')
- 'play The Food Programme' → play_audio(name='The Food Programme')
- 'play Today' → play_audio(name='Today')
- 'play Start the Week' → play_audio(name='Start the Week')

Other rules:
- Preserve British English spelling (programmes, colour).
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.

",
    bbc_episode_rule!()
);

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
                    "episode": {
                        "type": "string",
                        "description": "Which episode of the programme to play, when the \
                                        user names a position or a date alongside it. Set \
                                        the selector token VERBATIM, stripped of the filler \
                                        words 'the', 'episode' and 'one'. Examples: 'play \
                                        the previous More or Less' → name='More or Less', \
                                        episode='previous'; 'play last Saturday\'s More or \
                                        Less' → name='More or Less', episode='last \
                                        saturday'; 'play More or Less from yesterday' → \
                                        name='More or Less', episode='yesterday'. Leave \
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

pub const PLAYBACK_CONTROL_PROMPT_FRAGMENT: &str = "\
- `playback_control` — for bare commands controlling current audio. Map the trigger phrase to the wire action:
  - 'pause' / 'pause it' → action='pause'
  - 'resume' / 'continue' → action='resume'
  - 'stop' / 'halt' → action='stop'
  - 'louder' / 'turn it up' / 'volume up' → action='volume_up'
  - 'quieter' / 'turn it down' / 'volume down' → action='volume_down'
  - 'next' / 'skip' → action='next'
  - 'previous' / 'back' / 'go back' → action='previous'
  - 'restart' / 'play again' / 'start over' → action='restart'
  - 'back to live' / 'go live' / 'catch up' / 'return to live' → action='back_to_live'
  - 'rewind N seconds/minutes/hours' / 'go back N minutes' / 'skip back N seconds' → action='seek_relative', delta_s=-N (in seconds)
  - 'forward N seconds/minutes/hours' / 'fast forward N minutes' / 'skip ahead N seconds' → action='seek_relative', delta_s=+N (in seconds)
  - Examples: 'rewind 5 minutes' → action='seek_relative', delta_s=-300. 'fast forward 30 seconds' → action='seek_relative', delta_s=30. 'go back an hour' → action='seek_relative', delta_s=-3600.
  - Bare 'rewind' / 'forward' with no quantity: still emit action='seek_relative' with delta_s=0 — the orchestrator will refuse and ask for an amount.";

pub fn playback_control_tools() -> Vec<Value> {
    vec![playback_control_schema()]
}

fn playback_control_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "playback_control",
            "description": "Control playback already in progress. Do NOT use for 'play <name>' / 'put on <name>' requests — those start new content.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "pause", "resume", "stop",
                            "next", "previous", "restart",
                            "back_to_live",
                            "volume_up", "volume_down",
                            "seek_relative"
                        ],
                        "description": "The control to apply."
                    },
                    "delta_s": {
                        "type": "integer",
                        "description": "Signed seconds for action='seek_relative' (negative=rewind, positive=forward). Ignored for other actions."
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

// Deliberately example-free: verbatim example lines for the short status
// questions taught `gemma4:e4b-nvfp4` (think: false) to echo the example
// text as prose instead of making a structured tool call. The routing
// signal lives in the sentence below plus `now_playing_schema`'s
// description; the corpus replay covers "What's playing?" variants.
pub const NOW_PLAYING_PROMPT_FRAGMENT: &str = "\
- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'. A status question is a command like any other: answer it by calling the now_playing tool, never with prose.";

pub fn now_playing_tools() -> Vec<Value> {
    vec![now_playing_schema()]
}

fn now_playing_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "now_playing",
            "description": "Report what is currently playing. Call this for any \
                            now-playing status question — 'what's playing', 'what's on', \
                            'what am I listening to' — instead of answering in text.",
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
- 'for 10 minutes.' → start_timer(duration_secs=600) — speech recognition often clips 'set a timer' off the front; a bare duration phrase is still a start_timer request, never a refusal
- 'that timer, 10 seconds.' → start_timer(duration_secs=10)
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

When the user names a place ('in Flims', 'in Lugano', 'in London'), set `location` to that place name (verbatim, without the leading preposition). **Omit `location` entirely when the user doesn't name a place** — 'what's the weather', 'what's the weather here', 'is it raining in town' all use the household default and must NOT set `location`.

Weather examples (always emit a tool call):
- 'what's the weather' → weather_query(horizon='today')
- 'what's the weather today' → weather_query(horizon='today')
- 'what's the weather here' → weather_query(horizon='today')
- 'weather in town' → weather_query(horizon='today')
- 'what's the weather like today' → weather_query(horizon='today')
- 'how warm is it' → weather_query(horizon='today')
- 'is it going to rain' → weather_query(horizon='today')
- 'what's the weather in Flims' → weather_query(horizon='today', location='Flims')
- 'what's the weather like in Lugano today' → weather_query(horizon='today', location='Lugano')
- 'what's the weather tomorrow' → weather_query(horizon='tomorrow')
- 'is it going to rain tomorrow' → weather_query(horizon='tomorrow')
- 'is it raining in Lugano tomorrow' → weather_query(horizon='tomorrow', location='Lugano')
- 'give me the weather forecast for tomorrow' → weather_query(horizon='tomorrow')
- 'play the weather show' → weather_query(horizon='today') — 'play the weather' phrasings are still weather requests; answer with the tool call, never with a rephrased question
- 'what's the weather like this week' → weather_query(horizon='this_week')
- 'what's this week's weather forecast' → weather_query(horizon='this_week')
- 'what's the forecast for the week' → weather_query(horizon='this_week')
- 'what's the weather in Bern this week' → weather_query(horizon='this_week', location='Bern')";

pub fn weather_tools() -> Vec<Value> {
    vec![weather_query_schema()]
}

fn weather_query_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "weather_query",
            "description": "Report the weather forecast. By default for the household's location; \
                            when the user names a place, pass it as `location` and the orchestrator \
                            geocodes it. Use whenever the user asks about the weather, temperature, \
                            forecast, or rain (e.g. 'what's the weather', 'is it going to rain \
                            tomorrow', 'what's the forecast for this week', 'how warm is it in \
                            Lugano'). The orchestrator fetches the structured forecast and \
                            produces the spoken response — do not invent numbers.",
            "parameters": {
                "type": "object",
                "properties": {
                    "horizon": {
                        "type": "string",
                        "enum": ["today", "tomorrow", "this_week"],
                        "description": "Which forecast window the user asked for. Default to \
                                        'today' when the user doesn't specify a horizon."
                    },
                    "location": {
                        "type": "string",
                        "description": "Optional named location the user asked about (e.g. \
                                        'Flims', 'Lugano'). Omit when the user does not name a \
                                        place — the orchestrator uses the household default."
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

// ── Spotify ─────────────────────────────────────────────────────────────
//
// Spotify's primary routing path is the regex claim
// `\b(spotify|album|track|artist|playlist)\b` against the transcript
// (see `SpotifySkill::claim`). That path hits the scoped LLM with
// `tools=[play_spotify]` only.
//
// `play_spotify` is ALSO included in the aggregator's tool union
// (`default_intent_tools` / `default_intent_prompt`) as a safety net
// for ASR-degraded turns. When `RADIOBOX_ASR_FALLBACK=gemma_text`
// (the test opt-in) the aggregator receives the placeholder transcript
// and must still be able to dispatch Spotify (per memory
// `feedback_add_play_spotify_to_aggregator` /
// `feedback_picker_as_overlay_not_replacement`). Without this,
// "play X on spotify" said into a degraded ASR path hallucinates a
// `play_audio` call against BBC.

pub const SPOTIFY_PROMPT_FRAGMENT: &str = "\
- `play_spotify` — when the user mentions Spotify, or names a track / album / artist / playlist / podcast / genre as a music-account concept. \
Examples: 'play X on spotify', 'put on the new Charli XCX album', 'play Daily Mix 1', 'play running up that hill by placebo', 'play the podcast Hard Fork'. \
Prefer the structured fields (`track`, `album`, `artist`, `playlist`, `show`, `genre`, `year`) over the freeform `query`. Strip the word 'spotify' / 'on spotify' and filler words ('please', 'for me') from every field. \
Explicit type markers: 'the track <X>' or '<X> track' → set `track=<X>`; 'the album <X>' or '<X> album' → set `album=<X>`; 'the playlist <X>' or '<X> playlist' → set `playlist=<X>`; 'the podcast <X>' or '<X> podcast' → set `show=<X>`. For `show`, also strip leading recency filler ('latest', 'newest', 'the') before setting the field value — e.g. 'play the latest Hard Fork podcast' → show='Hard Fork' (not 'latest Hard Fork'); 'play the newest Pivot podcast on Spotify' → show='Pivot'. The marker noun itself is stripped from the field value. A 'by <Y>' clause sets `artist=<Y>` (not applicable for podcast markers). Explicit markers take precedence over any 'X by Y' lexical-cue guessing. \
Episode selector: when the user names WHICH episode of a podcast to play — a position ('previous', 'next', 'first', 'second', 'episode 5') or a relative date ('yesterday', 'Monday', 'last week') — set `episode` to that selector token VERBATIM, stripped of the filler words 'the', 'episode', and 'one'. Examples: 'play the previous Hard Fork' → show='Hard Fork', episode='previous'; 'play episode 5 of Hard Fork' → show='Hard Fork', episode='5'; 'play yesterday's Pivot' → show='Pivot', episode='yesterday'. Leave `episode` unset for a bare podcast request ('play the podcast Hard Fork'). \
Pick `play_spotify` over `play_audio` whenever the utterance contains the words 'spotify', 'album', 'track', 'artist', 'playlist', or 'podcast' — those are music-account concepts, not BBC programme titles.";

pub fn spotify_tools() -> Vec<Value> {
    vec![play_spotify_schema()]
}

pub fn play_spotify_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "play_spotify",
            "description": "Play a track, album, artist, playlist, or genre from Spotify. \
                            Prefer the structured fields — `track`, `album`, `artist`, \
                            `playlist`, `genre`, `year` — when the user signals one. Use \
                            `query` only as a freeform fallback when no structured field \
                            applies. Strip the word 'spotify' / 'on spotify' and filler \
                            words from every field.",
            "parameters": {
                "type": "object",
                "properties": {
                    "track": {
                        "type": "string",
                        "description": "Song title when the user signals track intent \
                                        (e.g. 'play running up that hill by placebo' → \
                                        track='running up that hill'). Combine with \
                                        `artist` when the user says 'X by Y'. Explicit \
                                        track marker example: 'play the track Wet Dream \
                                        by Wet Leg' → track='Wet Dream', artist='Wet \
                                        Leg' (the marker noun 'track' is stripped)."
                    },
                    "album": {
                        "type": "string",
                        "description": "Album name when the user signals album intent \
                                        (e.g. 'play the white album by the beatles' → \
                                        album='white album'). Combine with `artist` when \
                                        the user names the artist. Explicit album marker \
                                        example: 'play the Sam's Town Album on Spotify' \
                                        → album='Sam's Town' (the marker noun 'Album' \
                                        is stripped)."
                    },
                    "artist": {
                        "type": "string",
                        "description": "Artist name. Set on its own when the user names \
                                        only an artist (e.g. 'play Blur' → artist='Blur'). \
                                        Combine with `track` or `album` for 'X by Y'."
                    },
                    "playlist": {
                        "type": "string",
                        "description": "Playlist name when the user names a specific \
                                        playlist (e.g. 'play release radar' → \
                                        playlist='release radar', 'play Daily Mix 1' → \
                                        playlist='Daily Mix 1'). Explicit playlist \
                                        marker example: 'play the best of the Killers \
                                        playlist on Spotify' → playlist='best of the \
                                        Killers' (the marker noun 'playlist' is \
                                        stripped)."
                    },
                    "show": {
                        "type": "string",
                        "description": "Podcast show name when the user signals podcast \
                                        intent (e.g. 'play the podcast Hard Fork' → \
                                        show='Hard Fork'). Explicit podcast marker \
                                        examples: 'the podcast <X>' / '<X> podcast' / \
                                        'the <X> podcast' → show='<X>' (the marker \
                                        noun 'podcast' is stripped)."
                    },
                    "episode": {
                        "type": "string",
                        "description": "Which episode of a podcast SHOW to play, when \
                                        the user names a position or date alongside a \
                                        podcast. Set the selector token VERBATIM, \
                                        stripped of the filler words 'the', 'episode', \
                                        and 'one'. Examples: 'play the previous Hard \
                                        Fork' → show='Hard Fork', episode='previous'; \
                                        'play episode 5 of Hard Fork' → show='Hard \
                                        Fork', episode='5'; 'play yesterday's Pivot' → \
                                        show='Pivot', episode='yesterday'; 'play \
                                        Monday's Pivot' → show='Pivot', \
                                        episode='Monday'. Leave UNSET for a bare \
                                        podcast request ('play the podcast Hard Fork')."
                    },
                    "genre": {
                        "type": "string",
                        "description": "Genre or mood when the user names one (e.g. \
                                        'play some jazz' → genre='jazz')."
                    },
                    "year": {
                        "type": "string",
                        "description": "Year or year range when the user names one (e.g. \
                                        'from the 60s' → year='1960-1969', 'from 1995' → \
                                        year='1995')."
                    },
                    "query": {
                        "type": "string",
                        "description": "Freeform fallback when no structured field \
                                        applies. Strip 'on spotify', 'please', 'for me' \
                                        and other filler. May be empty when structured \
                                        fields are set."
                    },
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

// ── Maths and conversions ─────────────────────────────────────────────────

pub const MATHS_PROMPT_FRAGMENT: &str = "\
- `calculate` — for arithmetic and percentage calculations; `convert` — for unit and temperature conversions.
Cup means the metric cup (250 ml). Treat 'X percent of Y' as the expression '(X/100)*Y'.

Maths examples (always emit a tool call):
- 'what's twenty percent of eighty' → calculate(expression='(20/100)*80')
- 'what's 15% of 200' → calculate(expression='(15/100)*200')
- 'what's a third of 500' → calculate(expression='(1/3)*500')
- 'three plus four times five' → calculate(expression='3+(4*5)')
- 'triple 1 and a half cups' → calculate(expression='3*1.5')
- 'double 350 grams' → calculate(expression='2*350')
- 'halve 350 grams' → calculate(expression='350/2')
- 'how many ml in a cup' → convert(value=1, from_unit='cup', to_unit='ml')
- 'convert two cups to millilitres' → convert(value=2, from_unit='cup', to_unit='ml')
- '500 ml to cups' → convert(value=500, from_unit='ml', to_unit='cup')
- 'how many grams in an ounce' → convert(value=1, from_unit='oz', to_unit='g')
- 'how much does a cup of flour weigh' → convert(value=1, from_unit='cup', to_unit='g', ingredient='flour')
- 'how many grams in a cup of butter' → convert(value=1, from_unit='cup', to_unit='g', ingredient='butter')
- 'what's a stick of butter in grams' → convert(value=1, from_unit='stick', to_unit='g')
- 'what's gas mark 4 in celsius' → convert(value=4, from_unit='gas_mark', to_unit='celsius')
- 'what's 350 fahrenheit in gas mark' → convert(value=350, from_unit='fahrenheit', to_unit='gas_mark')
- 'what's a moderate oven in celsius' → convert(value=1, from_unit='moderate_oven', to_unit='celsius')
- 'what's a slow oven in fahrenheit' → convert(value=1, from_unit='slow_oven', to_unit='fahrenheit')";

pub fn maths_tools() -> Vec<Value> {
    vec![calculate_schema(), convert_schema()]
}

// ── Waste collection ────────────────────────────────────────────────────
//
// Aggregator-safety-net surface for the household waste-collection
// calendar (Küsnacht). Primary route is the regex claim in
// `WasteCollectionSkill`; this fragment + tool ensures ASR-degraded
// turns and picker-invalid-response paths still reach the skill.

pub const WASTE_COLLECTION_PROMPT_FRAGMENT: &str = "\
- `waste_collection_query` — when the user asks about a household waste pickup (cardboard / paper / refuse / green waste / Christmas tree / leaves, or their German equivalents Karton / Papier / Kehricht / Grüngut / Christbaum / Laub). Pick the matching `stream` from {karton, papier, kehricht, gruengut, christbaum, laub, sonderabfall_kuesnacht}, or use `stream='any'` when the user asks 'what's the next collection?' without naming a stream.

Waste examples (always emit a tool call):
- 'when is the next cardboard collection' → waste_collection_query(stream='karton')
- 'when's the next paper pickup' → waste_collection_query(stream='papier')
- 'wann ist die nächste Kartonsammlung' → waste_collection_query(stream='karton')
- 'is the bin day tomorrow' → waste_collection_query(stream='kehricht')
- 'when does green waste go out' → waste_collection_query(stream='gruengut')
- 'when do they pick up the Christmas trees' → waste_collection_query(stream='christbaum')
- 'when is the leaf collection' → waste_collection_query(stream='laub')
- 'what's the next collection' → waste_collection_query(stream='any')";

pub fn waste_collection_tools() -> Vec<Value> {
    vec![waste_collection_query_schema()]
}

fn waste_collection_query_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "waste_collection_query",
            "description": "Look up the next household waste-collection date for the configured \
                            municipality (Küsnacht). Use whenever the user asks when a specific \
                            waste stream is collected (cardboard, paper, refuse, green waste, \
                            Christmas tree, leaves, or German equivalents) or asks 'what's the \
                            next collection?'. The orchestrator computes the date from a \
                            hand-curated calendar — do not invent dates.",
            "parameters": {
                "type": "object",
                "properties": {
                    "stream": {
                        "type": "string",
                        "enum": [
                            "karton",
                            "papier",
                            "kehricht",
                            "gruengut",
                            "christbaum",
                            "laub",
                            "sonderabfall_kuesnacht",
                            "any"
                        ],
                        "description": "Canonical stream id. Map English / colloquial / German \
                                        family phrasings to one of the listed values. Use 'any' \
                                        only when the user does not name a stream."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["stream", "heard_text"]
            }
        }
    })
}

pub fn calculate_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "calculate",
            "description": "Evaluate an arithmetic expression. Use for percentage calculations, \
                            fractions, multiplier verbs (triple/double/halve), and simple \
                            arithmetic. The orchestrator evaluates the expression \
                            deterministically — do not compute the result yourself.",
            "parameters": {
                "type": "object",
                "properties": {
                    "expression": {
                        "type": "string",
                        "description": "Arithmetic expression using only +, -, *, /, parentheses, \
                                        and decimal numbers. The orchestrator evaluates this \
                                        deterministically — do not compute the result yourself, \
                                        just emit the expression. Treat 'percent of' as /100, \
                                        e.g. 'twenty percent of eighty' → '(20/100)*80'."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["expression", "heard_text"]
            }
        }
    })
}

pub fn convert_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "convert",
            "description": "Convert a value between units. Supports mass, volume, distance, \
                            temperature, gas marks, semantic oven temperatures, and the stick \
                            alias. Supply `ingredient` when crossing volume↔mass.",
            "parameters": {
                "type": "object",
                "properties": {
                    "value": {
                        "type": "number",
                        "description": "The numeric value to convert."
                    },
                    "from_unit": {
                        "type": "string",
                        "description": "Source unit. Accepted ids: g, kg, mg, oz, lb, ml, l, \
                                        cup, tbsp, tsp, fl_oz, cm, m, mm, km, in, ft, celsius, \
                                        fahrenheit, stick (mass alias = 113 g), gas_mark, \
                                        slow_oven, moderate_oven, hot_oven, very_hot_oven. \
                                        Semantic-oven aliases are accepted only as from_unit."
                    },
                    "to_unit": {
                        "type": "string",
                        "description": "Target unit. Same set as from_unit except semantic-oven \
                                        aliases (slow_oven, moderate_oven, hot_oven, \
                                        very_hot_oven) are not accepted as to_unit. \
                                        cup is the metric cup (250 ml)."
                    },
                    "ingredient": {
                        "type": "string",
                        "description": "Optional. Required when crossing volume↔mass — supply \
                                        the ingredient name as the user said it. Recognised: \
                                        flour, sugar, brown sugar, butter, oats, rice, honey, \
                                        milk, water, cocoa, almonds, salt. Unknown ingredients \
                                        return a graceful refusal. Omit for pure unit conversions."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["value", "from_unit", "to_unit", "heard_text"]
            }
        }
    })
}

// ── Control lights ──────────────────────────────────────────────────────
//
// Voice on/off control for configured lighting zones (kitchen / balcony
// MVP; future zones simply add YAML entries). The primary route is the
// regex claim in `ControlLightsSkill`; this fragment + tool ensures
// ASR-degraded turns and picker-invalid-response paths still reach the
// skill.

pub const CONTROL_LIGHTS_PROMPT_FRAGMENT: &str = "\
- `control_lights_zone_set` — when the user asks to turn a configured lighting zone on/off OR to set its colour, white tone, or scene.
  - `zone`: map the room the user named to the CLOSEST configured zone listed in the tool's `zone` description, even when the words don't match exactly. 'sitting room' / 'lounge' → 'living room'; 'outside' → 'balcony'; 'the kids' room' → the closest bedroom / play area. Always pick the nearest configured zone — never invent a zone that isn't listed.
  - For on/off pass `state`. For a colour/white/scene request pass `description`. A colour command implies the zone turns on.
  - `description`: the user's colour word is often NOT one of the vocabulary names. You MUST translate it to the CLOSEST name in the known vocabulary listed in the tool's `description` field and emit THAT name — never echo the user's original colour word when it is not in the list, and never emit a hex/temperature. Think: which listed colour is this shade? A fruit/gem/object colour maps to its colour ('lemon' → 'yellow', 'emerald' → 'green', 'scarlet' → 'red', 'sky' → 'sky blue').
  - Hue zones support colour; Shelly relay zones (e.g. `kitchen`) are on/off only.

Lights examples (always emit a tool call):
- 'turn the kitchen lights on' → control_lights_zone_set(zone='kitchen', state='on')
- 'kitchen lights off' → control_lights_zone_set(zone='kitchen', state='off')
- 'balcony lights on' → control_lights_zone_set(zone='balcony', state='on')
- 'turn the outside lights off' → control_lights_zone_set(zone='balcony', state='off')
- 'turn the sitting room lights on' → control_lights_zone_set(zone='living room', state='on')
- 'set the balcony lights to sea green' → control_lights_zone_set(zone='balcony', description='sea green')
- 'set the balcony lights to lemon' → control_lights_zone_set(zone='balcony', description='yellow')  (lemon is not a vocabulary name → nearest is 'yellow')
- 'make the living room lights emerald' → control_lights_zone_set(zone='living room', description='green')  (emerald → nearest 'green')
- 'set the balcony lights to scarlet' → control_lights_zone_set(zone='balcony', description='red')  (scarlet → nearest 'red')
- 'make the balcony really bright warm white' → control_lights_zone_set(zone='balcony', description='really bright warm white')
- 'balcony party mode' → control_lights_zone_set(zone='balcony', description='party mode')";

/// The colour / white-tone / scene names advertised to the LLM so it can
/// normalise an unknown spoken colour ("banana") onto a known entry
/// ("yellow"). This mirror lives in `radiobox-common` because the static
/// `default_intent_*` path (CLI / eval) cannot reach the orchestrator's
/// `colour.rs` (crate layering: common ← voice ← orchestrator). The
/// orchestrator's live path uses `colour::known_vocabulary()` directly;
/// an orchestrator-side equality test asserts the two never drift (the
/// same mirror-plus-test pattern as `playback_control` action enum). Keep
/// in lock-step with `colour::NAMED_COLOURS` / `WHITE_TONES` / `SCENES`
/// (the homophone alias "see green" is intentionally excluded).
pub const CONTROL_LIGHTS_COLOUR_VOCAB: &[&str] = &[
    // Representative named colours (the resolver accepts the full W3C set via
    // csscolorparser; this is the curated guidance palette for the LLM, incl.
    // a few light/dark/pale forms so qualifiers are seen as first-class).
    "red",
    "green",
    "lime",
    "blue",
    "yellow",
    "cyan",
    "magenta",
    "orange",
    "amber",
    "gold",
    "pink",
    "hot pink",
    "deep pink",
    "purple",
    "violet",
    "indigo",
    "turquoise",
    "teal",
    "sea green",
    "forest green",
    "spring green",
    "olive",
    "lime green",
    "sky blue",
    "light blue",
    "light cyan",
    "pale turquoise",
    "light green",
    "royal blue",
    "navy",
    "dark blue",
    "steel blue",
    "coral",
    "salmon",
    "tomato",
    "crimson",
    "maroon",
    "brown",
    "chocolate",
    "tan",
    "beige",
    "khaki",
    "lavender",
    "plum",
    "orchid",
    "peach",
    "mint",
    "ivory",
    "silver",
    "gray",
    "grey",
    "white",
    // White tones
    "candlelight",
    "moonlight",
    "warm white",
    "soft white",
    "neutral white",
    "cool white",
    "daylight",
    "warm",
    "cool",
    "cold",
    // Scenes (the bare "party" alias is intentionally not advertised — only
    // "party mode", whose canonical confirmation reads "party mode").
    "dim evening",
    "party mode",
];

/// Representative configured zones for the static `default_intent_*` path,
/// which has no live `LightsRuntime`. Mirrors the production roster so the
/// CLI/eval surface can exercise near-miss snapping (e.g. 'sitting room' →
/// 'living room'). The orchestrator's live path builds this list from the
/// actual runtime zones instead (see `ControlLightsSkill::tool_subset`).
pub const CONTROL_LIGHTS_REPRESENTATIVE_ZONES: &[&str] = &[
    "kitchen",
    "balcony",
    "living room",
    "dining area",
    "dining sofa",
    "lily bedroom",
    "master bedroom",
    "over dining table",
    "play area",
    "study",
];

pub fn control_lights_tools() -> Vec<Value> {
    let zones: Vec<String> = CONTROL_LIGHTS_REPRESENTATIVE_ZONES
        .iter()
        .map(|s| s.to_string())
        .collect();
    vec![control_lights_zone_set_schema(
        &zones,
        CONTROL_LIGHTS_COLOUR_VOCAB,
    )]
}

/// Build the `control_lights_zone_set` tool schema from a live (or
/// representative) zone roster and the known colour vocabulary, so the
/// LLM-facing vocabulary stays in lock-step with what the orchestrator can
/// actually resolve. `zones` are canonical zone names; `colour_vocab` is
/// the set of resolvable colour / white-tone / scene names.
pub fn control_lights_zone_set_schema(zones: &[String], colour_vocab: &[&str]) -> Value {
    let zone_list = zones.join(", ");
    let colour_list = colour_vocab.join(", ");
    let zone_desc = format!(
        "Canonical zone name. Must be one of the configured zones: {zone_list}. \
         Map the room the user named to the CLOSEST of these by meaning — a spoken \
         synonym (e.g. 'sitting room', 'lounge', 'outside') maps to whichever listed \
         zone is nearest — and emit that configured name verbatim. Never emit a zone \
         that is not in this list."
    );
    let description_desc = format!(
        "Colour / white-tone / scene for the zone. Map the colour the user named to the \
         CLOSEST entry in this known vocabulary and emit that entry verbatim (e.g. 'banana' \
         → 'yellow', 'aubergine' → 'purple'): {colour_list}. Do NOT invent hex or \
         colour-temperature values and do NOT pass a word outside this list. A brightness \
         modifier the user spoke ('bright', 'dim', '30 percent') may be prefixed (e.g. \
         'really bright warm white'). Provide this instead of `state` for a colour command; \
         it implies the zone turns on."
    );
    json!({
        "type": "function",
        "function": {
            "name": "control_lights_zone_set",
            "description": "Control a configured lighting zone: turn it on/off, or set a colour / white tone / scene. Map the spoken room to the closest configured zone and the spoken colour to the closest vocabulary entry. Pass EITHER `state` (on/off) OR `description` (a colour/white/scene vocabulary entry).",
            "parameters": {
                "type": "object",
                "properties": {
                    "zone": {
                        "type": "string",
                        "description": zone_desc
                    },
                    "state": {
                        "type": "string",
                        "enum": ["on", "off"],
                        "description": "Binary on/off. Provide this OR `description`, not both."
                    },
                    "description": {
                        "type": "string",
                        "description": description_desc
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["zone", "heard_text"]
            }
        }
    })
}

// ── Default aggregate (for `intent()` / CLI / tests) ─────────────────────

/// Assemble the system prompt + tool list that today's orchestrator
/// router presents to the intent LLM. Used by `radiobox_voice::intent`
/// (the CLI/test/eval entry point that doesn't have access to an
/// `OrchestratorContext`).
///
/// Order mirrors the `LlmFallthroughSkill` aggregator's registration
/// order.
// ── Help (voice-help) ───────────────────────────────────────────────────
// Fragment + negative few-shots validated by the 01 spike
// (.scratch/voice-help/RESULTS.md, Mode A: zero turn-stealing over 14
// question-shaped commands). Edit with the corpus-replay gate in hand —
// the negative examples are what keeps question-shaped COMMANDS acting.

pub const HELP_PROMPT_FRAGMENT: &str = "\
- `help` — ONLY when the user asks a question ABOUT the assistant's own features: what it can do, or HOW to use a feature ('what can you do', 'how do I set a timer', 'how do timers work', 'can I set more than one timer'). These are how-to questions, not requests to act.
  NEVER use `help` for a request to actually DO something now, even when it is phrased as a question: 'can you play radio 4' → play_live_radio; 'can you set a timer for five minutes' → start_timer; 'how much time is left on the timer' → query_timer (a status request about a running timer, not a how-to question); 'what's the weather today' → weather_query.

Help examples:
- 'what can you do' → help()
- 'how do I set a timer' → help(topic='timers', subtopic='basics')
- 'can I set two timers at once' → help(topic='timers', subtopic='multiple')
- 'how do I cancel a timer' → help(topic='timers', subtopic='manage')
- 'how does the shopping list work' → help(topic='shopping')
- 'can you play radio 4' → play_live_radio(station='radio 4') — request to act, NOT help
- 'set a pasta timer for ten minutes' → start_timer(duration_secs=600) — request to act, NOT help
- 'er i was play radio 2' → play_live_radio(station='radio 2') — a garbled or mis-transcribed play command is still a play command, NOT now_playing and NOT help";

/// `help` tool schema over the given authored topics: the topic enum is
/// derived from the topic ids (closed set — mirrors how the follow-up
/// decider was tamed), the subtopic stays a free string defended by the
/// nearest-subtopic fallback at dispatch. The orchestrator's `HelpSkill`
/// passes its registry-assembled catalog; `default_intent_tools` passes
/// [`crate::help_topics::default_topics`].
pub fn help_tool(topics: &[&crate::help_topics::HelpTopic]) -> Value {
    let topic_ids: Vec<&str> = topics.iter().map(|t| t.id).collect();
    let subtopic_hints: Vec<String> = topics
        .iter()
        .filter(|t| t.subtopics.len() > 1)
        .map(|t| {
            let subs: Vec<&str> = t.subtopics.iter().map(|s| s.id).collect();
            format!("{}: {}", t.id, subs.join("|"))
        })
        .collect();
    let subtopic_desc = if subtopic_hints.is_empty() {
        "Omit unless one clearly fits.".to_string()
    } else {
        format!(
            "Subtopic within the topic, when one clearly fits ({}). Omit if none clearly fits.",
            subtopic_hints.join("; ")
        )
    };
    json!({
        "type": "function",
        "function": {
            "name": "help",
            "description": "Explain what the assistant can do or how to use a feature. Use ONLY \
                            for questions about the assistant's own capabilities ('what can you \
                            do', 'how do I set a timer', 'how do multiple timers work'). NEVER \
                            for requests to perform an action now, even question-shaped ones \
                            ('can you play radio 4', 'how much time is left on the timer').",
            "parameters": {
                "type": "object",
                "properties": {
                    "topic": {
                        "type": "string",
                        "enum": topic_ids,
                        "description": "Feature area the user is asking about. Omit for a \
                                        general 'what can you do'."
                    },
                    "subtopic": {
                        "type": "string",
                        "description": subtopic_desc
                    },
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

pub fn default_intent_prompt() -> String {
    [
        SHARED_HEADER,
        BBC_PROMPT_FRAGMENT,
        PLAYBACK_CONTROL_PROMPT_FRAGMENT,
        NOW_PLAYING_PROMPT_FRAGMENT,
        SHOPPING_LIST_PROMPT_FRAGMENT,
        TIMER_PROMPT_FRAGMENT,
        STOP_EVERYTHING_PROMPT_FRAGMENT,
        WEATHER_PROMPT_FRAGMENT,
        SPOTIFY_PROMPT_FRAGMENT,
        MATHS_PROMPT_FRAGMENT,
        WASTE_COLLECTION_PROMPT_FRAGMENT,
        CONTROL_LIGHTS_PROMPT_FRAGMENT,
        HELP_PROMPT_FRAGMENT,
        SHARED_FOOTER,
    ]
    .join("\n\n")
}

pub fn default_intent_tools() -> Vec<Value> {
    let mut tools = bbc_tools();
    tools.extend(playback_control_tools());
    tools.extend(now_playing_tools());
    tools.extend(shopping_list_tools());
    tools.extend(timer_tools());
    tools.extend(stop_everything_tools());
    tools.extend(weather_tools());
    tools.extend(spotify_tools());
    tools.extend(maths_tools());
    tools.extend(waste_collection_tools());
    tools.extend(control_lights_tools());
    tools.push(help_tool(&crate::help_topics::default_topics()));
    tools
}

// ── Structural tests (slice S3) ─────────────────────────────────────────

#[cfg(test)]
mod s3_structural_tests {
    use super::*;

    /// Spec requirement `speech-understanding/Playback control action
    /// vocabulary covers the full runtime enum` — the schema enum equals
    /// the snake_case wire form of every `PlaybackAction` variant.
    /// Re-narrowing the enum trips this test before it reaches the eval
    /// corpus.
    #[test]
    fn playback_control_schema_matches_runtime_enum() {
        let tools = playback_control_tools();
        assert_eq!(
            tools.len(),
            1,
            "playback_control should be exactly one tool"
        );
        let enum_values = tools[0]["function"]["parameters"]["properties"]["action"]["enum"]
            .as_array()
            .expect("action.enum is an array")
            .iter()
            .map(|v| v.as_str().expect("enum value is string").to_string())
            .collect::<std::collections::BTreeSet<_>>();
        let expected = [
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
        .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            enum_values, expected,
            "playback_control.action enum drift — spec requires the ten snake_case PlaybackAction wire values"
        );
    }

    /// `heard_text` is mandatory on every tool's schema. The S3 design
    /// reframes it as a parse-fidelity self-check; accidental drops must
    /// trip a test failure rather than silently weakening the signal.
    #[test]
    fn heard_text_is_required_in_every_tool_schema() {
        let tools = default_intent_tools();
        assert!(!tools.is_empty(), "default tool list is empty");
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
                "tool '{name}' does not list heard_text in required: {required:?}"
            );
            let props = tool["function"]["parameters"]["properties"]
                .as_object()
                .unwrap_or_else(|| panic!("tool '{name}' has no `properties` object"));
            assert!(
                props.contains_key("heard_text"),
                "tool '{name}' has no heard_text in properties"
            );
        }
    }

    /// Spec scenario "Aggregator footer carries the cross-skill bare-stop
    /// / bare-pause rules". Guards against accidental removal of the
    /// disambiguation block when S3 follow-up work edits the footer.
    #[test]
    fn shared_footer_carries_cross_skill_rules() {
        for needle in [
            "playback_control(action='stop')",
            "playback_control(action='pause')",
            "playback_control(action='resume')",
            "timer",
        ] {
            assert!(
                SHARED_FOOTER.contains(needle),
                "SHARED_FOOTER missing cross-skill rule containing '{needle}'"
            );
        }
    }

    /// Spec REMOVED requirement: the refuse-on-out-of-scope rule shipped
    /// in S3. Guards against accidental re-introduction. The word
    /// "refuse" still appears once in the wake-phrase rule ("never refuse
    /// or call a tool because of it"), so we check for the specific
    /// out-of-scope phrasing.
    #[test]
    fn shared_footer_does_not_carry_refuse_rule() {
        assert!(
            !SHARED_FOOTER.contains("outside the supported tools"),
            "SHARED_FOOTER reintroduced the refuse-on-out-of-scope rule that S3 removed"
        );
    }

    #[test]
    fn maths_schemas_require_heard_text() {
        for schema in [calculate_schema(), convert_schema()] {
            let name = schema["function"]["name"].as_str().expect("tool has name");
            let required = schema["function"]["parameters"]["required"]
                .as_array()
                .unwrap_or_else(|| panic!("tool '{name}' has no `required` array"))
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>();
            assert!(
                required.contains(&"heard_text"),
                "maths tool '{name}' does not list heard_text in required"
            );
        }
    }

    #[test]
    fn maths_tools_returns_two_entries() {
        let tools = maths_tools();
        assert_eq!(
            tools.len(),
            2,
            "maths_tools() must return exactly 2 entries"
        );
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["function"]["name"].as_str().expect("tool has name"))
            .collect();
        assert!(
            names.contains(&"calculate"),
            "maths_tools() missing 'calculate'"
        );
        assert!(
            names.contains(&"convert"),
            "maths_tools() missing 'convert'"
        );
    }

    #[test]
    fn default_intent_tools_includes_maths() {
        let tools = default_intent_tools();
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["function"]["name"].as_str().expect("tool has name"))
            .collect();
        assert!(
            names.contains(&"calculate"),
            "default_intent_tools() missing 'calculate'"
        );
        assert!(
            names.contains(&"convert"),
            "default_intent_tools() missing 'convert'"
        );
    }

    #[test]
    fn default_intent_prompt_includes_maths_fragment() {
        let prompt = default_intent_prompt();
        assert!(
            prompt.contains("Cup means the metric cup"),
            "default_intent_prompt() does not contain maths fragment marker"
        );
    }
}

// ── BBC episode-selector rule (bbc-episode-stepping D5) ─────────────────

#[cfg(test)]
mod bbc_episode_rule_tests {
    use super::*;

    /// D5: the extraction rule is stated once and included by BOTH the
    /// aggregator fragment and the scoped BBC system prompt, so the two
    /// cannot drift.
    #[test]
    fn both_bbc_prompts_include_the_shared_episode_rule() {
        assert!(
            !BBC_EPISODE_RULE.trim().is_empty(),
            "BBC_EPISODE_RULE must not be empty"
        );
        assert!(
            BBC_PROMPT_FRAGMENT.contains(BBC_EPISODE_RULE),
            "BBC_PROMPT_FRAGMENT must include BBC_EPISODE_RULE verbatim"
        );
        assert!(
            BBC_SCOPED_SYSTEM_PROMPT.contains(BBC_EPISODE_RULE),
            "BBC_SCOPED_SYSTEM_PROMPT must include BBC_EPISODE_RULE verbatim"
        );
    }

    /// The rule carries the spec's examples and the strip-from-`name`
    /// clause; the scoped prompt keeps its verbatim-copy rule for `name`
    /// (guards the nvfp4 famous-title hallucination).
    #[test]
    fn episode_rule_states_the_spec_examples() {
        for anchor in [
            "VERBATIM",
            "'the'",
            "'episode'",
            "'one'",
            "play the previous More or Less",
            "episode='previous'",
            "last Saturday's More or Less",
            "episode='last saturday'",
            "episode='yesterday'",
        ] {
            assert!(
                BBC_EPISODE_RULE.contains(anchor),
                "BBC_EPISODE_RULE missing `{anchor}`"
            );
        }
        assert!(
            BBC_SCOPED_SYSTEM_PROMPT.contains("CRITICAL — copy the title verbatim"),
            "the verbatim-copy rule for `name` must stay intact"
        );
    }
}
