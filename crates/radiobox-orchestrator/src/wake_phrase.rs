//! Wake-phrase strip applied to ASR transcripts before LLM dispatch.
//!
//! See `openspec/changes/unified-barge-in/specs/speech-understanding/spec.md`.
//! The strip applies only to `/listen` requests with `source=wakeword` —
//! the preroll ring buffer on the satellite causes the wake phrase
//! ("hey jarvis") to be present in the dispatched WAV, and the LLM should
//! see only the command.

use regex::{Regex, RegexBuilder};

/// Outcome of applying the wake-phrase strip to a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StripOutcome {
    /// Regex matched and removed a prefix; the remaining non-whitespace
    /// transcript is here.
    Stripped(String),
    /// Regex matched but the post-strip transcript is empty or
    /// whitespace-only (the captured WAV held only the wake phrase).
    StrippedEmpty,
    /// Regex did not match the start of the transcript; caller should
    /// fall through with the unstripped transcript.
    Missed,
}

/// Policy gate around [`strip`] and [`strip_follow_up`]. Dispatches on
/// `source`:
///
/// - `"wakeword"` → [`strip`] with the configured wakeword regex. The
///   preroll ring buffer on the satellite guarantees the WAV starts with
///   the wake phrase, so the aggressive fallback alternations (bare leading
///   j-word, "now this is" mishearing heuristic) are safe.
/// - `"follow_up"` → [`strip_follow_up`] with a fixed, conservative pattern.
///   A follow-up transcript has no such guarantee — normal utterances like
///   "jump back thirty seconds", "just play radio 4", "jazz please" must
///   NOT be stripped. Follow-up strictly requires an explicit
///   hey/hi/ok/okay/ay/may/my prefix before a j-word.
/// - any other value → `StripOutcome::Missed`.
pub fn maybe_strip(source: &str, transcript: &str, pattern: &str) -> StripOutcome {
    match source {
        "wakeword" => strip(transcript, pattern),
        "follow_up" => strip_follow_up(transcript),
        _ => StripOutcome::Missed,
    }
}

/// Apply the wake-phrase strip to `transcript`.
///
/// Strategy: find the **last** match of the wake-phrase pattern anywhere in
/// the transcript and return everything that comes after it. Live ASR output
/// from Whisper-base.en often contains hallucinated dialogue noise before
/// the wake phrase (e.g. `"- nothing. - hey, jarvis."`); a strict start-anchored
/// match misses those, leaving the LLM to wrestle with the noise. Taking
/// everything-after-last-wake-phrase eats the leading hallucination AND any
/// repeated wake phrases.
///
/// `pattern` is a regex string; it is compiled case-insensitively. A
/// malformed pattern is logged once and falls through as `Missed` —
/// the wake-phrase strip is best-effort and never load-bearing.
pub fn strip(transcript: &str, pattern: &str) -> StripOutcome {
    let re = match compile(pattern) {
        Ok(re) => re,
        Err(err) => {
            tracing::warn!(
               pattern = %pattern,
               error = %err,
                "wake.strip_regex_invalid; falling through unstripped"
            );
            return StripOutcome::Missed;
        }
    };
    let Some(last_match) = re.find_iter(transcript).last() else {
        return StripOutcome::Missed;
    };
    let remainder = transcript[last_match.end()..].trim();
    if remainder.is_empty() {
        StripOutcome::StrippedEmpty
    } else {
        StripOutcome::Stripped(remainder.to_string())
    }
}

/// Fixed, conservative wake-phrase pattern for `source=follow_up`.
///
/// Unlike `DEFAULT_PATTERN`, this does NOT include the bare-leading-j-word
/// fallback or the "now this is" mishearing heuristic — those are only safe
/// for `source=wakeword` where the satellite preroll buffer guarantees the
/// audio started with the wake phrase. A follow-up transcript could be any
/// user utterance, so we require an explicit hey/hi/ok/okay/ay/may/my
/// prefix before a j-word.
const FOLLOW_UP_WAKE_PREFIX_PATTERN: &str =
    r"^\s*-?\s*(?:\b(?:hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+";

/// Apply the wake-phrase strip to a `source=follow_up` transcript.
///
/// Uses a fixed, start-anchored, case-insensitive pattern. A match at the
/// start of the transcript means the user re-uttered the wake phrase;
/// everything after it is the actual command. A non-match is a `Missed` —
/// the LLM should see the full transcript.
pub fn strip_follow_up(transcript: &str) -> StripOutcome {
    let re = match compile(FOLLOW_UP_WAKE_PREFIX_PATTERN) {
        Ok(re) => re,
        Err(err) => {
            tracing::warn!(
            error = %err,
              "wake.follow_up_regex_invalid; falling through unstripped"
            );
            return StripOutcome::Missed;
        }
    };
    let Some(m) = re.find(transcript) else {
        return StripOutcome::Missed;
    };
    if m.start() != 0 {
        return StripOutcome::Missed;
    };
    let remainder = transcript[m.end()..].trim();
    if remainder.is_empty() {
        StripOutcome::StrippedEmpty
    } else {
        StripOutcome::Stripped(remainder.to_string())
    }
}

fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern).case_insensitive(true).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keep in sync with the default in `config.rs` (the source of truth at
    // runtime). Strategy: "hey,"-style prefix followed by any j-word covers
    // jarvis / java / javid / jevis / jarbis / jerves / etc. — every
    // observed Whisper mis-hearing of "jarvis" starts with `j`. The third
    // alternation handles the "now this is" mistranscription of "Jarvis,"
    // — observed on UTM 2026-05-22, see
    // `.scratch/wake-strip-now-this-is-jarvis-mishearing/`.
    const DEFAULT_PATTERN: &str = r"(\b(hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+|^\s*-?\s*j\w+[,.!?\s\-]+|^\s*-?\s*now\s+this\s+is[,.!?\s\-]+";

    #[test]
    fn default_strip_removes_hey_jarvis_prefix() {
        let out = strip("hey jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
    }

    #[test]
    fn default_strip_handles_ay_jarvis_mis_transcription() {
        let out = strip("ay jarvis what's the time", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("what's the time".to_string()));
    }

    #[test]
    fn default_strip_handles_hi_jarvis() {
        let out = strip("hi jarvis stop", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("stop".to_string()));
    }

    #[test]
    fn default_strip_handles_my_jarvis_mis_transcription() {
        // Whisper occasionally hears "hey jarvis" as "my jarvis" or
        // "my job" — observed on the kitchen Pi 2026-05-18 via
        // `make trace-pi`. Both should strip cleanly.
        let out = strip("my jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
        let out = strip("my job play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
    }

    #[test]
    fn default_strip_is_case_insensitive() {
        let out = strip("Hey Jarvis Play Radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("Play Radio 4".to_string()));
    }

    #[test]
    fn default_strip_handles_punctuation_tail() {
        let out = strip("hey jarvis, play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
    }

    #[test]
    fn strip_misses_on_no_wake_prefix() {
        // "play radio 4" alone — no wake phrase. The default pattern
        // requires the literal "jarvis" so this is a miss.
        let out = strip("play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Missed);
    }

    #[test]
    fn strip_eats_garbage_before_wake_phrase() {
        // New strategy (2026-05-12): take everything after the LAST wake-phrase
        // match. ASR hallucinations like "- nothing. - hey, jarvis." appear
        // before the real wake phrase; the strip should swallow them.
        let out = strip("please hey jarvis do something", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("do something".to_string()));
    }

    #[test]
    fn strip_handles_whisper_hallucinated_nothing_prefix() {
        // Direct evidence from UTM 2026-05-12: whisper-base.en transcribed a
        // captured "hey jarvis" as "- nothing. - hey, jarvis." (dialogue-mode
        // hallucination on a mostly-silent WAV with the wake phrase).
        let out = strip("- nothing. - hey, jarvis.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn strip_empty_returns_stripped_empty_for_phrase_only() {
        let out = strip("hey jarvis", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn strip_empty_returns_stripped_empty_with_trailing_punctuation() {
        let out = strip("hey jarvis.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn strip_empty_returns_stripped_empty_with_trailing_whitespace() {
        let out = strip("hey jarvis    ", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn jarvis_without_hey_prefix_strips_via_fallback() {
        // Updated 2026-05-15: the strip now has a fallback branch that
        // matches a bare leading j-word (without a "hey,"-style prefix).
        // ASR DOES occasionally drop "hey" entirely (UTM journal showed
        // raw_transcript="java stop." for "hey jarvis stop"); since the
        // strip only runs on source=wakeword, a leading j-word is
        // overwhelmingly the wake phrase mis-transcribed.
        let out = strip("jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
    }

    #[test]
    fn invalid_regex_falls_through_as_miss() {
        let out = strip("hey jarvis play radio 4", "([invalid");
        assert_eq!(out, StripOutcome::Missed);
    }

    #[test]
    fn maybe_strip_bypasses_strip_for_non_wakeword_source() {
        // `radiobox listen <wav>` (source=cli) MUST NOT strip — the WAV
        // may contain "hey jarvis" but no satellite preroll prepended it.
        let out = maybe_strip("cli", "hey jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Missed);
    }

    #[test]
    fn maybe_strip_applies_strip_for_wakeword_source() {
        let out = maybe_strip("wakeword", "hey jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
    }

    #[test]
    fn maybe_strip_returns_empty_for_wake_phrase_only_via_wakeword() {
        let out = maybe_strip("wakeword", "hey jarvis", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    // --- UTM-observed Whisper-base.en transcription noise -----------------

    #[test]
    fn strip_handles_leading_dash_from_whisper_dialogue_mode() {
        // Whisper-base.en often prefixes utterances with "- " in dialogue
        // mode. Without leading-punct tolerance the strip misses, the LLM
        // sees raw wake-phrase text, and refuses → 500.
        let out = strip("- hey, jarvis.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn strip_handles_repeated_wake_phrases() {
        // Live evidence: ASR transcribed a "hey jarvis stop" as "- hey,
        // jarvis. - hey, jarvis." (no command captured, doubled phrase).
        let out = strip("- hey, jarvis. - hey, jarvis.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn strip_handles_jarvis_misheard_as_java() {
        // "hey jarvis stop" → "hey, java stong" — jarvis→java, stop→stong.
        // The "stong" garbage must not block stripping the wake phrase; the
        // LLM is responsible for handling residual noise.
        let out = strip("hey, java stong.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("stong.".to_string()));
    }

    #[test]
    fn strip_handles_may_jarvis_mishearing() {
        // UTM 2026-05-15: Whisper transcribed "Hey Jarvis, play the
        // killers on Spotify" as "may jarvis play the killers on
        // spotify." — `hey` rendered as `may`. Added to the prefix
        // alternation alongside hey/hi/ok/okay/ay.
        let out = strip("may jarvis play the killers on spotify", DEFAULT_PATTERN);
        assert_eq!(
            out,
            StripOutcome::Stripped("play the killers on spotify".to_string())
        );
    }

    #[test]
    fn strip_handles_bare_leading_jword_without_hey_prefix() {
        // Whisper occasionally drops "hey" entirely and emits a bare
        // leading j-word — observed on UTM 2026-05-15 with
        // raw_transcript="java stop." for "hey jarvis stop". The wake
        // source guarantees the audio captured was a wake-phrase event,
        // so a leading j-word is overwhelmingly the mis-heard wake phrase.
        let out = strip("java stop.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("stop.".to_string()));
        let out = strip("jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
        // Leading dialogue dash + bare j-word.
        let out = strip("- java pause", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("pause".to_string()));
    }

    #[test]
    fn strip_does_not_eat_jword_in_middle_of_real_command() {
        // Defence against the fallback's over-reach: a non-leading
        // j-word in real content must NOT be stripped. The fallback
        // alternative is anchored at start, so "play java tutorial"
        // falls through unchanged.
        let out = strip("play java tutorial", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Missed);
    }

    #[test]
    fn strip_handles_jarbis_mishearing() {
        let out = strip("hey jarbis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
    }

    #[test]
    fn strip_accepts_hey_jarvis_with_or_without_comma() {
        for sep in &[" ", ", ", ",", ", ", "-"] {
            let input = format!("hey{sep}jarvis play radio 4");
            let out = strip(&input, DEFAULT_PATTERN);
            assert_eq!(
                out,
                StripOutcome::Stripped("play radio 4".to_string()),
                "expected separator {sep:?} to match"
            );
        }
    }

    #[test]
    fn strip_handles_arbitrary_j_word_mishearing() {
        // The j\w+ heuristic covers javid, jevis, jarviss, jeremy, jericho
        // — anything Whisper might invent that starts with j.
        for v in &["javid", "jevis", "jeremy", "jericho", "jarviss", "jervais"] {
            let input = format!("hey {v} play radio 4");
            let out = strip(&input, DEFAULT_PATTERN);
            assert_eq!(
                out,
                StripOutcome::Stripped("play radio 4".to_string()),
                "expected strip to handle '{v}' as wake-phrase variant"
            );
        }
    }

    #[test]
    fn strip_handles_command_after_doubled_wake() {
        // "hey jarvis hey jarvis stop" or noise causing the wake phrase to
        // repeat before the actual command.
        let out = strip("hey jarvis hey jarvis stop", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("stop".to_string()));
    }

    #[test]
    fn strip_handles_command_after_leading_dash_and_wake() {
        let out = strip("- hey jarvis, stop", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("stop".to_string()));
    }

    // UTM 2026-05-22: Whisper transcribed "Jarvis, set volume 7" as
    // "now this is set volume 7." — observed during the
    // add-absolute-volume-set verification turn. The wake-word fired
    // (source=wakeword), so a non-content leading phrase is
    // overwhelmingly a mis-transcription of the wake word.
    #[test]
    fn strip_handles_now_this_is_jarvis_mishearing() {
        let out = strip("now this is set volume 7.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("set volume 7.".to_string()));
    }

    #[test]
    fn strip_handles_now_this_is_with_comma_variant() {
        let out = strip("now this is, play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
    }

    #[test]
    fn strip_handles_now_this_is_case_insensitive() {
        let out = strip("Now This Is, stop", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("stop".to_string()));
    }

    /// Defence against over-reach: only the exact "now this is" phrase
    /// strips. Other "now"-prefixed phrasings ("now playing", "now
    /// then") MUST NOT match — they're legitimate content or different
    /// commands.
    #[test]
    fn strip_does_not_eat_now_playing_or_now_then() {
        assert_eq!(
            strip("now playing radio 4", DEFAULT_PATTERN),
            StripOutcome::Missed
        );
        assert_eq!(strip("now then", DEFAULT_PATTERN), StripOutcome::Missed);
        assert_eq!(
            strip("now this works", DEFAULT_PATTERN),
            StripOutcome::Missed
        );
    }

    // --- prod incident 2026-07-08 — follow-up wake-prefix not stripped
    // Ref: .scratch/voice-turn-mixup/01-followup-wake-prefix-not-stripped.md

    #[test]
    fn followup_strips_hey_jarvis_with_comma_and_period() {
        let out = maybe_strip("follow_up", "hey jarvis, set volume 7.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("set volume 7.".to_string()));
    }

    #[test]
    fn followup_strips_hey_jarvis_without_punctuation() {
        let out = maybe_strip("follow_up", "hey jarvis set volume 7", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("set volume 7".to_string()));
    }

    #[test]
    fn followup_strips_my_jarvis_prefix() {
        let out = maybe_strip("follow_up", "my jarvis stop", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("stop".to_string()));
    }

    #[test]
    fn followup_misses_command_without_wake_prefix() {
        let out = maybe_strip("follow_up", "set volume 7", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Missed);
    }

    #[test]
    fn followup_stripped_empty_for_wake_phrase_only() {
        let out = maybe_strip("follow_up", "hey jarvis", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn followup_stripped_empty_for_wake_phrase_with_trailing_punct() {
        let out = maybe_strip("follow_up", "hey jarvis.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
    }

    #[test]
    fn followup_conservatism_no_false_strips() {
        // Defence against over-reach: none of these should strip when
        // source=follow_up — they contain no wake-phrase prefix.
        let cases = [
            "jump back thirty seconds",
            "just play radio 4",
            "jazz please",
            "play hey jude",
            "now this is set volume 7.",
        ];
        for case in cases {
            let out = maybe_strip("follow_up", case, DEFAULT_PATTERN);
            assert_eq!(
                out,
                StripOutcome::Missed,
                "expected '{}' to be a miss, not a strip",
                case
            );
        }
    }
}
