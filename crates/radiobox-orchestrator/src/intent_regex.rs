//! Closed-set regex pre-parser for ASR transcripts.
//!
//! [`match_command`] runs a fixed list of patterns on a (lowercased) transcript
//! and returns `Some(Command)` for canonical phrases, `None` otherwise. Anything
//! that doesn't match falls through to gemma in the orchestrator's `/listen`
//! handler.
//!
//! Scope is intentionally narrow: live-radio stations, playback control,
//! timers, and `stop everything`. Programme play (`PlayAudio`) is **not**
//! included — programme names are open-ended and gemma's job.

use std::sync::LazyLock;

use radiobox_voice::{Command, PlaybackAction};
use regex::Regex;

pub fn match_command(transcript: &str) -> Option<Command> {
    let heard_text = transcript.trim().to_string();
    let normalised = normalise(&heard_text);

    for entry in PATTERNS.iter() {
        if let Some(caps) = entry.regex.captures(&normalised) {
            if let Some(cmd) = (entry.handler)(&caps, &heard_text) {
                return Some(cmd);
            }
        }
    }
    None
}

/// Lowercase, strip punctuation, collapse internal whitespace, and drop a few
/// utterance-edge fillers so patterns don't have to enumerate them.
fn normalise(s: &str) -> String {
    let lower = s.to_lowercase();
    let no_punct = PUNCT_RE.replace_all(&lower, " ");
    let no_lead_filler = FILLER_LEAD_RE.replace(&no_punct, "").into_owned();
    WHITESPACE_RE.replace_all(&no_lead_filler, " ").trim().to_string()
}

static FILLER_LEAD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:please|okay|ok|yeah|yes|um|uh|er|hey)\s+").unwrap()
});
static WHITESPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static PUNCT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.,!?;:]").unwrap());

struct PatternEntry {
    regex: Regex,
    handler: fn(&regex::Captures<'_>, &str) -> Option<Command>,
}

static PATTERNS: LazyLock<Vec<PatternEntry>> = LazyLock::new(|| {
    let mk = |re: &str, handler: fn(&regex::Captures<'_>, &str) -> Option<Command>| PatternEntry {
        regex: Regex::new(re).unwrap(),
        handler,
    };

    let station_phrase = STATION_PHRASE_INNER;

    // Order matters. More specific patterns must come before more general ones —
    // "stop everything" before "stop", timer-bound playback verbs before bare
    // playback verbs, station "play radio 4" before bare "radio 4".
    vec![
        // ---------- Stop everything (highest priority) ----------
        mk(r"^stop everything$", |_, h| {
            Some(Command::StopEverything { heard_text: h.to_string() })
        }),

        // ---------- Timer commands (must precede bare playback verbs) ----------
        mk(r"^(?:cancel|stop) (?:the )?timer$", |_, h| {
            Some(Command::CancelTimer { heard_text: h.to_string() })
        }),
        mk(r"^pause (?:the )?timer$", |_, h| {
            Some(Command::PauseTimer { heard_text: h.to_string() })
        }),
        mk(r"^resume (?:the )?timer$", |_, h| {
            Some(Command::ResumeTimer { heard_text: h.to_string() })
        }),
        // "How long left", "How long left on the timer", "Check the timer", "How long until the timer goes off"
        mk(
            r"^(?:how long (?:left|until|is left|is there|to go)(?: on (?:the )?timer)?|check (?:the )?timer|time (?:left|remaining))(?: on (?:the )?timer)?$",
            |_, h| Some(Command::QueryTimer { heard_text: h.to_string() }),
        ),
        // Extend: "Add 5 minutes", "Add 5 minutes to the timer", "Extend the timer by 5 minutes"
        mk(
            r"^(?:add (?P<dur>.+?)(?: to (?:the )?timer)?|extend (?:the )?timer (?:by )?(?P<dur2>.+))$",
            |c, h| {
                let dur = c.name("dur").or_else(|| c.name("dur2"))?.as_str();
                let secs = parse_duration(dur)?;
                Some(Command::ExtendTimer { delta_secs: secs, heard_text: h.to_string() })
            },
        ),
        // Set: "Set a 10 minute timer", "Set a timer for 10 minutes", "Start a 5 minute timer"
        mk(
            r"^(?:set|start) (?:a |the )?(?:(?P<dur1>.+?) timer|timer (?:for |of )(?P<dur2>.+))$",
            |c, h| {
                let dur = c.name("dur1").or_else(|| c.name("dur2"))?.as_str();
                let secs = parse_duration(dur)?;
                Some(Command::StartTimer { duration_secs: secs, heard_text: h.to_string() })
            },
        ),

        // ---------- Live radio (with optional "play"-style verbs) ----------
        // "Play Radio 4", "Play 6 Music", "Play 1Xtra", "Play the World Service"
        mk(
            &format!(r"^play (?:the )?(?P<s>{station_phrase})$"),
            |c, h| {
                let station = c.name("s")?.as_str().to_string();
                Some(Command::PlayLiveRadio { station, heard_text: h.to_string() })
            },
        ),
        // "Stick on Radio 2", "Put on Radio 4", "Put the World Service on", "Can you put on Radio 4 please"
        mk(
            &format!(
                r"^(?:can you )?(?:put|stick) (?:on )?(?:the )?(?P<s>{station_phrase})(?: on)?(?: please)?$"
            ),
            |c, h| {
                let station = c.name("s")?.as_str().to_string();
                Some(Command::PlayLiveRadio { station, heard_text: h.to_string() })
            },
        ),
        // "I want to listen to 6 Music"
        mk(
            &format!(r"^i (?:want to|wanna|would like to) listen to (?:the )?(?P<s>{station_phrase})$"),
            |c, h| {
                let station = c.name("s")?.as_str().to_string();
                Some(Command::PlayLiveRadio { station, heard_text: h.to_string() })
            },
        ),
        // Bare station: "Radio 4", "BBC Radio 4", "6 Music", "World Service"
        mk(&format!(r"^(?P<s>{station_phrase})$"), |c, h| {
            let station = c.name("s")?.as_str().to_string();
            Some(Command::PlayLiveRadio { station, heard_text: h.to_string() })
        }),

        // ---------- Bare playback control (after timer/station) ----------
        mk(r"^stop$", |_, h| {
            Some(Command::PlaybackControl {
                action: PlaybackAction::Stop,
                heard_text: h.to_string(),
            })
        }),
        mk(r"^pause$", |_, h| {
            Some(Command::PlaybackControl {
                action: PlaybackAction::Pause,
                heard_text: h.to_string(),
            })
        }),
        mk(r"^resume$", |_, h| {
            Some(Command::PlaybackControl {
                action: PlaybackAction::Resume,
                heard_text: h.to_string(),
            })
        }),
        mk(r"^(?:next|skip)$", |_, h| {
            Some(Command::PlaybackControl {
                action: PlaybackAction::Next,
                heard_text: h.to_string(),
            })
        }),
        mk(r"^(?:louder|turn (?:it|that) up|volume up)$", |_, h| {
            Some(Command::PlaybackControl {
                action: PlaybackAction::VolumeUp,
                heard_text: h.to_string(),
            })
        }),
        mk(r"^(?:quieter|turn (?:it|that) down|volume down)$", |_, h| {
            Some(Command::PlaybackControl {
                action: PlaybackAction::VolumeDown,
                heard_text: h.to_string(),
            })
        }),
    ]
});

/// Inner alternation for any station phrase. Used as a named-group inside
/// pattern strings. Captures the whole station noun phrase verbatim — the
/// existing `radiobox_voice::resolve::resolve_station` canonicalises it
/// (handles "BBC", word-form digits, spacing).
const STATION_PHRASE_INNER: &str = r"(?:bbc )?(?:radio (?:[1-6](?: ?xtra| extra)?|one(?: ?xtra)?|two|three|four(?: extra)?|five(?: live| sports? extra)?|six)|six music|6 music|asian network|world service|1 ?xtra|one ?xtra|five live|5 live)";

// ============================================================================
// Duration parsing
// ============================================================================

/// Parse a duration phrase like "10 minutes", "an hour", "half an hour",
/// "an hour and a half" into seconds. Returns `None` for unrecognised forms.
pub fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim();
    // Special multi-word phrases.
    match s {
        "half an hour" | "half hour" | "a half hour" => return Some(1800),
        "half a minute" => return Some(30),
        "an hour and a half" | "a hour and a half" | "one and a half hours" => {
            return Some(5400)
        }
        _ => {}
    }
    // "<n> and a half <unit>" — e.g. "two and a half hours"
    if let Some(caps) = HALF_RE.captures(s) {
        let n_str = caps.name("n")?.as_str();
        let unit = caps.name("u")?.as_str();
        let n = word_to_int(n_str)?;
        let unit_secs = unit_to_secs(unit)?;
        return Some(n * unit_secs + unit_secs / 2);
    }
    // "<n> <unit>(s)"
    let caps = NUMBER_UNIT_RE.captures(s)?;
    let n_str = caps.name("n")?.as_str();
    let unit = caps.name("u")?.as_str();
    let n = word_to_int(n_str)?;
    let unit_secs = unit_to_secs(unit)?;
    Some(n * unit_secs)
}

static HALF_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<n>[a-z]+|\d+) and a half (?P<u>seconds?|minutes?|hours?)$").unwrap()
});

static NUMBER_UNIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<n>\d+|an?|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|ninety)\s+(?P<u>seconds?|minutes?|hours?|secs?|mins?|hrs?)$"
    ).unwrap()
});

fn unit_to_secs(u: &str) -> Option<u64> {
    Some(match u {
        "second" | "seconds" | "sec" | "secs" => 1,
        "minute" | "minutes" | "min" | "mins" => 60,
        "hour" | "hours" | "hr" | "hrs" => 3600,
        _ => return None,
    })
}

fn word_to_int(s: &str) -> Option<u64> {
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    Some(match s {
        "a" | "an" | "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "ninety" => 90,
        _ => return None,
    })
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_voice::resolve::resolve;

    fn assert_station(transcript: &str, expected_id: &str) {
        let cmd = match_command(transcript)
            .unwrap_or_else(|| panic!("no match for {transcript:?}"));
        let resolved = resolve(cmd).unwrap_or_else(|e| panic!("resolve failed for {transcript:?}: {e}"));
        match resolved.playable {
            radiobox_voice::ResolvedPlayable::LiveStation(id) => {
                assert_eq!(id, expected_id, "{transcript:?} resolved wrong station");
            }
            other => panic!("{transcript:?} resolved to {other:?}, expected LiveStation"),
        }
    }

    fn assert_no_match(transcript: &str) {
        if let Some(cmd) = match_command(transcript) {
            panic!("expected no match for {transcript:?}, got {cmd:?}");
        }
    }

    // ---------- Stations: canonical play-prefix forms ----------
    #[test]
    fn station_play_radio_one_through_six_music() {
        assert_station("Play Radio 1", "bbc_radio_one");
        assert_station("Play Radio 2", "bbc_radio_two");
        assert_station("Play Radio 3", "bbc_radio_three");
        assert_station("Play Radio 4", "bbc_radio_fourfm");
        assert_station("Play Radio 4 Extra", "bbc_radio_four_extra");
        assert_station("Play 5 Live", "bbc_radio_five_live");
        assert_station("Play 6 Music", "bbc_6music");
    }

    #[test]
    fn station_play_world_service_and_asian_network() {
        assert_station("Play the World Service", "bbc_world_service");
        assert_station("Play the Asian Network", "bbc_asian_network");
    }

    #[test]
    fn station_play_1xtra_variants() {
        assert_station("Play 1Xtra", "bbc_1xtra");
        assert_station("Play Radio 1Xtra", "bbc_1xtra");
        assert_station("Play 1xtra", "bbc_1xtra");
    }

    // ---------- Stations: spike-identified gaps ----------
    #[test]
    fn gap_i_want_to_listen_to_6_music() {
        assert_station("I want to listen to 6 Music", "bbc_6music");
    }

    #[test]
    fn gap_put_the_world_service_on() {
        assert_station("Put the World Service on", "bbc_world_service");
    }

    #[test]
    fn gap_radio_four_word_form() {
        assert_station("Radio Four", "bbc_radio_fourfm");
    }

    #[test]
    fn gap_bbc_radio_4() {
        assert_station("BBC Radio 4", "bbc_radio_fourfm");
    }

    #[test]
    fn gap_radio_one_bare() {
        assert_station("Radio One", "bbc_radio_one");
    }

    #[test]
    fn gap_six_music_bare() {
        assert_station("Six Music", "bbc_6music");
    }

    // ---------- Stations: conversational wrappings ----------
    #[test]
    fn station_can_you_put_on_radio_4_please() {
        assert_station("Can you put on Radio 4, please", "bbc_radio_fourfm");
        assert_station("Can you put on Radio 4 please", "bbc_radio_fourfm");
    }

    #[test]
    fn station_stick_on_radio_2() {
        assert_station("Stick on Radio 2", "bbc_radio_two");
    }

    // ---------- Playback control bare forms ----------
    #[test]
    fn bare_stop_is_playback_stop() {
        let cmd = match_command("Stop").unwrap();
        match cmd {
            Command::PlaybackControl { action, .. } => assert_eq!(action, PlaybackAction::Stop),
            other => panic!("expected playback stop, got {other:?}"),
        }
    }

    #[test]
    fn bare_pause_is_playback_pause() {
        let cmd = match_command("Pause").unwrap();
        match cmd {
            Command::PlaybackControl { action, .. } => assert_eq!(action, PlaybackAction::Pause),
            other => panic!("expected playback pause, got {other:?}"),
        }
    }

    #[test]
    fn bare_resume_is_playback_resume() {
        let cmd = match_command("Resume").unwrap();
        match cmd {
            Command::PlaybackControl { action, .. } => assert_eq!(action, PlaybackAction::Resume),
            other => panic!("expected playback resume, got {other:?}"),
        }
    }

    #[test]
    fn bare_louder_quieter_next() {
        match match_command("Louder").unwrap() {
            Command::PlaybackControl { action, .. } => assert_eq!(action, PlaybackAction::VolumeUp),
            other => panic!("got {other:?}"),
        }
        match match_command("Quieter").unwrap() {
            Command::PlaybackControl { action, .. } => {
                assert_eq!(action, PlaybackAction::VolumeDown)
            }
            other => panic!("got {other:?}"),
        }
        match match_command("Turn it up").unwrap() {
            Command::PlaybackControl { action, .. } => assert_eq!(action, PlaybackAction::VolumeUp),
            other => panic!("got {other:?}"),
        }
        match match_command("Turn it down").unwrap() {
            Command::PlaybackControl { action, .. } => {
                assert_eq!(action, PlaybackAction::VolumeDown)
            }
            other => panic!("got {other:?}"),
        }
        match match_command("Next").unwrap() {
            Command::PlaybackControl { action, .. } => assert_eq!(action, PlaybackAction::Next),
            other => panic!("got {other:?}"),
        }
    }

    // ---------- Adversarial: "stop the timer" must NOT match playback stop ----------
    #[test]
    fn stop_the_timer_is_cancel_timer_not_playback_stop() {
        let cmd = match_command("Stop the timer").unwrap();
        assert!(matches!(cmd, Command::CancelTimer { .. }), "got {cmd:?}");
    }

    #[test]
    fn pause_the_timer_is_pause_timer_not_playback_pause() {
        let cmd = match_command("Pause the timer").unwrap();
        assert!(matches!(cmd, Command::PauseTimer { .. }), "got {cmd:?}");
    }

    #[test]
    fn resume_the_timer_is_resume_timer_not_playback_resume() {
        let cmd = match_command("Resume the timer").unwrap();
        assert!(matches!(cmd, Command::ResumeTimer { .. }), "got {cmd:?}");
    }

    #[test]
    fn stop_everything_is_its_own_command_not_playback_stop() {
        let cmd = match_command("Stop everything").unwrap();
        assert!(matches!(cmd, Command::StopEverything { .. }), "got {cmd:?}");
    }

    // ---------- Timer commands ----------
    #[test]
    fn set_timer_canonical_forms() {
        match match_command("Set a 10 minute timer").unwrap() {
            Command::StartTimer { duration_secs, .. } => assert_eq!(duration_secs, 600),
            other => panic!("got {other:?}"),
        }
        match match_command("Set a timer for 10 minutes").unwrap() {
            Command::StartTimer { duration_secs, .. } => assert_eq!(duration_secs, 600),
            other => panic!("got {other:?}"),
        }
        match match_command("Start a 5 minute timer").unwrap() {
            Command::StartTimer { duration_secs, .. } => assert_eq!(duration_secs, 300),
            other => panic!("got {other:?}"),
        }
        match match_command("Set a timer for half an hour").unwrap() {
            Command::StartTimer { duration_secs, .. } => assert_eq!(duration_secs, 1800),
            other => panic!("got {other:?}"),
        }
        match match_command("Set a 30 second timer").unwrap() {
            Command::StartTimer { duration_secs, .. } => assert_eq!(duration_secs, 30),
            other => panic!("got {other:?}"),
        }
        match match_command("Set a one hour timer").unwrap() {
            Command::StartTimer { duration_secs, .. } => assert_eq!(duration_secs, 3600),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn extend_timer_forms() {
        match match_command("Add 5 minutes").unwrap() {
            Command::ExtendTimer { delta_secs, .. } => assert_eq!(delta_secs, 300),
            other => panic!("got {other:?}"),
        }
        match match_command("Add 5 minutes to the timer").unwrap() {
            Command::ExtendTimer { delta_secs, .. } => assert_eq!(delta_secs, 300),
            other => panic!("got {other:?}"),
        }
        match match_command("Extend the timer by 5 minutes").unwrap() {
            Command::ExtendTimer { delta_secs, .. } => assert_eq!(delta_secs, 300),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn query_timer_forms() {
        let cmd = match_command("How long left").unwrap();
        assert!(matches!(cmd, Command::QueryTimer { .. }), "got {cmd:?}");
        let cmd = match_command("How long left on the timer").unwrap();
        assert!(matches!(cmd, Command::QueryTimer { .. }), "got {cmd:?}");
        let cmd = match_command("Check the timer").unwrap();
        assert!(matches!(cmd, Command::QueryTimer { .. }), "got {cmd:?}");
    }

    #[test]
    fn cancel_timer_forms() {
        let cmd = match_command("Cancel the timer").unwrap();
        assert!(matches!(cmd, Command::CancelTimer { .. }), "got {cmd:?}");
        let cmd = match_command("Cancel timer").unwrap();
        assert!(matches!(cmd, Command::CancelTimer { .. }), "got {cmd:?}");
    }

    // ---------- Misses (must fall through to gemma) ----------
    #[test]
    fn open_ended_programme_play_falls_through() {
        // Programme play is not in the closed set — gemma's job.
        assert_no_match("Play Desert Island Discs");
        assert_no_match("Play In Our Time");
        assert_no_match("Play the kitchen cabinet");
    }

    #[test]
    fn search_query_falls_through() {
        assert_no_match("Find documentaries about space");
        assert_no_match("Search for desert island discs");
    }

    #[test]
    fn shopping_list_falls_through() {
        assert_no_match("Add bread to the shopping list");
    }

    #[test]
    fn now_playing_falls_through() {
        // Could be added later; not in the closed set today.
        assert_no_match("What's playing");
    }

    #[test]
    fn unknown_station_falls_through() {
        // The ASR transcribed nonsense — the regex shouldn't try to be clever,
        // it should return None and let gemma deal with it.
        assert_no_match("Play Radio 99");
    }

    // ---------- Duration parser unit tests ----------
    #[test]
    fn duration_parser_basic() {
        assert_eq!(parse_duration("10 minutes"), Some(600));
        assert_eq!(parse_duration("5 minutes"), Some(300));
        assert_eq!(parse_duration("30 seconds"), Some(30));
        assert_eq!(parse_duration("1 hour"), Some(3600));
        assert_eq!(parse_duration("a hour"), Some(3600));
        assert_eq!(parse_duration("an hour"), Some(3600));
        assert_eq!(parse_duration("a minute"), Some(60));
    }

    #[test]
    fn duration_parser_word_forms() {
        assert_eq!(parse_duration("five minutes"), Some(300));
        assert_eq!(parse_duration("ten minutes"), Some(600));
        assert_eq!(parse_duration("twenty minutes"), Some(1200));
        assert_eq!(parse_duration("one hour"), Some(3600));
    }

    #[test]
    fn duration_parser_special_phrases() {
        assert_eq!(parse_duration("half an hour"), Some(1800));
        assert_eq!(parse_duration("an hour and a half"), Some(5400));
        assert_eq!(parse_duration("two and a half hours"), Some(9000));
    }

    #[test]
    fn duration_parser_rejects_garbage() {
        assert_eq!(parse_duration("blue minute"), None);
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("minutes"), None);
    }
}
