//! The timer tool JSON schemas (start/cancel/pause/resume/extend/query).
//!
//! Split out of [`crate::skill_prompts`] (shrink-on-touch), which keeps the
//! prompt prose. Re-exported from there, so every existing
//! `skill_prompts::timer_tools` call site is unchanged.

use serde_json::{json, Value};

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
