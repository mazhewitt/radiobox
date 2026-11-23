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

/// Data table of known ASR mis-renderings of the wake phrase, tried BEFORE
/// the regex pass for `source=wakeword` only. See
/// `openspec/changes/fuzzy-wake-prefix-strip/` and
/// `.scratch/archive/voice-reliability/03-fuzzy-wake-prefix-strip.md`.
///
/// Each entry is a start-anchored, case-insensitive, punctuation-tolerant
/// sequence of normalized word tokens. Corpus source: the 2026-07-24/25
/// household bench (small.en and medium.en renderings of "hey jarvis"), plus
/// large-v3's "thank you jarvis": with the example-command initial prompt it
/// glues the prompt's closing "Thank you." onto a clipped "ey jarvis"
/// (`.scratch/asr-prod-corpus-eval/01-design.md`, 2026-11-01).
/// Every entry's first word is distinct, so match order does not affect
/// which entry (if any) fires — listed longest-first for readability.
/// [`fuzzy_wake_prefix_entries_have_unique_first_words`] enforces this.
///
/// REJECTED entry: `&["play", "jarvis"]` (would have covered the medium.en
/// rendering "play jarvis resume."). Dropped in review — it regressed the
/// legitimate command "play jarvis cocker" (Pulp), stripping it to "cocker".
/// "play jarvis <artist/track>" is an unbounded, plausible real request
/// (any artist/track/podcast named "Jarvis ..."); the one corpus clip this
/// entry targeted is rare enough that over-stripping real content words
/// outweighs it. See `proposal.md`'s Risk section. If "play jarvis resume."
/// (or similar) recurs, revisit with an end-of-utterance guard (e.g. only
/// fire when nothing follows "jarvis", which "resume." satisfies but "play
/// jarvis cocker" does not) rather than re-adding the unguarded entry.
const FUZZY_WAKE_PREFIXES: &[&[&str]] = &[
    &["the", "day", "job", "is"],
    &["your", "job", "is"],
    &["my", "job", "is"],
    &["thank", "you", "jarvis"],
    &["good", "job"],
    &["great", "jarvis"],
    &["job", "is"],
    &["javas"],
    &["javis"],
];

/// Split `transcript` into normalized (lowercased) word tokens plus their
/// original byte ranges, so a fuzzy match can locate the remainder in the
/// un-normalized transcript.
fn tokenize(transcript: &str) -> Vec<(String, std::ops::Range<usize>)> {
    // Pattern is a compile-time-valid literal; the unwrap can't fail.
    let word_re = Regex::new(r"[A-Za-z']+").unwrap();
    word_re
        .find_iter(transcript)
        .map(|m| (m.as_str().to_lowercase(), m.range()))
        .collect()
}

/// Try the fuzzy wake-prefix table against `transcript`. Returns
/// `Some((outcome, removed_text))` on a match, `None` on a miss (caller
/// falls through to the regex pass).
///
/// Guards:
/// - Start-anchored: the first token must begin at byte 0 modulo leading
///   whitespace/dashes (matches the same dialogue-dash tolerance as the
///   regex pass) — a table word appearing mid-utterance must never strip.
/// - Whole-transcript match (no content left) yields `StrippedEmpty`, same
///   short-circuit as the regex pass and never a bare "nothing changed".
fn strip_fuzzy_wake_prefix(transcript: &str) -> Option<(StripOutcome, String)> {
    let tokens = tokenize(transcript);
    let (_, first_range) = tokens.first()?;
    let prefix = &transcript[..first_range.start];
    if !prefix.chars().all(|c| c.is_whitespace() || c == '-') {
        return None;
    }
    for entry in FUZZY_WAKE_PREFIXES {
        if entry.len() > tokens.len() {
            continue;
        }
        let is_match = entry
            .iter()
            .zip(tokens.iter())
            .all(|(expected, (word, _))| *expected == word);
        if !is_match {
            continue;
        }
        let end = tokens[entry.len() - 1].1.end;
        let removed = transcript[..end].trim().to_string();
        let remainder = transcript[end..]
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .trim()
            .to_string();
        let outcome = if remainder.is_empty() {
            StripOutcome::StrippedEmpty
        } else {
            StripOutcome::Stripped(remainder)
        };
        return Some((outcome, removed));
    }
    None
}

/// Most words an utterance may contain and still be read as "the wake
/// phrase and nothing else". Three covers every rendering seen so far
/// ("i'm dave jarvis", "thank you, jarvis") while keeping the rule well
/// clear of anything sentence-shaped.
const WAKE_ONLY_MAX_WORDS: usize = 3;

/// Last-resort pass for `source=wakeword`: a SHORT utterance that ENDS in a
/// j-word, with nothing after it, is the wake phrase however the ASR heard
/// the "hey".
///
/// The prefix table and the regex both work forwards — they need to
/// recognise what came BEFORE the j-word. Whisper, given ~700 ms of audio
/// with no context, invents that word freely: "happy jarvis", "stay
/// jarvis", "i'm dave jarvis" were all observed for a plain "hey jarvis",
/// on the dev VM and in prod on the XVF3800 alike. Enumerating the
/// inventions is unbounded; what is stable is the shape.
///
/// This runs ONLY after both other passes have missed, so it can never
/// change an outcome they already decided, and only for `source=wakeword`,
/// where the satellite's preroll guarantees the audio opened with the wake
/// phrase — a trailing j-word in that window IS the wake phrase.
///
/// The guard is the one this file argued for when it rejected the
/// `["play", "jarvis"]` table entry: fire only when NOTHING follows the
/// j-word. "play jarvis cocker" keeps its content word. The residual edge
/// is a bare two-word request that ends in the name (e.g. "play jarvis"),
/// which becomes a boop; with the re-prompt window behind that boop
/// (`.scratch/archive/boop-then-nothing-listens/01`) the user is asked again rather
/// than dropped, which is why the trade is worth taking. Seven days of prod
/// contained no such request.
fn strip_wake_only_utterance(transcript: &str) -> Option<(StripOutcome, String)> {
    let tokens = tokenize(transcript);
    if tokens.is_empty() || tokens.len() > WAKE_ONLY_MAX_WORDS {
        return None;
    }
    let (last_word, last_range) = tokens.last()?;
    if !last_word.starts_with('j') {
        return None;
    }
    // Nothing but punctuation may follow the j-word — a digit or letter
    // after it means there is content, and content means a request.
    if transcript[last_range.end..]
        .chars()
        .any(|c| c.is_alphanumeric())
    {
        return None;
    }
    let removed = transcript.trim().to_string();
    tracing::info!(
        transcript = %removed,
        "wake.strip_wake_only_utterance: short trailing-j-word utterance read as the wake phrase"
    );
    Some((StripOutcome::StrippedEmpty, removed))
}

/// Composed entry point for `source=wakeword`: try the fuzzy wake-prefix
/// table first (issue 03), then fall back to [`strip`] with `pattern`.
/// Returns the strip outcome plus, when the fuzzy table fired, the text it
/// removed — `http::listen` logs that as `stripped_fuzzy`/`fuzzy_removed`
/// so the nightly audit (issue 06) can watch for over-stripping.
///
/// `source=follow_up` and other sources are unaffected by the fuzzy table —
/// callers should keep using [`maybe_strip`] for those, which never applies
/// the fuzzy pass.
pub fn strip_wakeword(transcript: &str, pattern: &str) -> (StripOutcome, Option<String>) {
    if let Some((outcome, removed)) = strip_fuzzy_wake_prefix(transcript) {
        return (outcome, Some(removed));
    }
    match strip(transcript, pattern) {
        // Both forward-looking passes missed: the ASR invented a first word
        // the table does not know. Fall back to the shape of the utterance.
        StripOutcome::Missed => match strip_wake_only_utterance(transcript) {
            Some((outcome, removed)) => (outcome, Some(removed)),
            None => (StripOutcome::Missed, None),
        },
        outcome => (outcome, None),
    }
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

    /// A short utterance ending in a j-word, with nothing after it, is the
    /// wake phrase — whatever whisper made of the "hey". These four are the
    /// renderings observed in the wild: the first three on the dev VM
    /// 2026-07-30 and, crucially, in seven days of PROD logs on the
    /// XVF3800 too (2× "happy jarvis.", 1× "stay jarvis.", 1× "thank you,
    /// jarvis."). None matches the prefix table or the regex, so each was
    /// routed to the LLM as if it were a command — no boop, no window, and
    /// the user left talking to a box that had already moved on.
    #[test]
    fn wake_only_utterance_strips_however_whisper_heard_the_hey() {
        for heard in [
            "happy jarvis.",
            "stay jarvis.",
            "i'm dave jarvis.",
            "thank you, jarvis.",
        ] {
            let (out, _) = strip_wakeword(heard, DEFAULT_PATTERN);
            assert_eq!(
                out,
                StripOutcome::StrippedEmpty,
                "{heard:?} is the wake phrase and nothing else"
            );
        }
    }

    /// The rule carries the end-of-utterance guard this file already argued
    /// for when it rejected the `["play", "jarvis"]` table entry: it fires
    /// only when NOTHING follows the j-word, so "play jarvis cocker" keeps
    /// its content word and a real request is never shortened.
    #[test]
    fn wake_only_utterance_leaves_anything_after_the_j_word_alone() {
        let (out, _) = strip_wakeword("play jarvis cocker", DEFAULT_PATTERN);
        assert_ne!(
            out,
            StripOutcome::StrippedEmpty,
            "a j-word with content after it is a request, not a wake phrase"
        );
        let (out, _) = strip_wakeword("hey jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
        // Past the word budget — a sentence that happens to end in the name
        // is left for the existing passes to judge.
        let (out, _) = strip_wakeword("tell me all about jarvis", DEFAULT_PATTERN);
        assert_ne!(out, StripOutcome::StrippedEmpty);
    }

    /// `source=follow_up` has no preroll guaranteeing a wake phrase, so a
    /// short utterance ending in a j-word there is just an utterance.
    #[test]
    fn wake_only_utterance_rule_is_wakeword_source_only() {
        assert_eq!(
            maybe_strip("follow_up", "happy jarvis.", DEFAULT_PATTERN),
            StripOutcome::Missed
        );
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

    // spec: speech-understanding/whitespace-only-post-strip-transcript-is-treated-as-empty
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

    // spec: wake-word-loop/one-shot-command-spoken-across-the-wake-word-is-captured-intact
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

    // --- fuzzy wake-prefix table (issue 03) --------------------------------
    // `.scratch/archive/voice-reliability/03-fuzzy-wake-prefix-strip.md` — small.en
    // and medium.en both render "hey jarvis" as content words ("my job is",
    // "great jarvis", "your job is", ...) that survive the literal-ish
    // regex pass and poison routing. `strip_wakeword` tries a start-anchored
    // data-table fuzzy pass BEFORE the regex pass, for source=wakeword only.

    #[test]
    fn fuzzy_strips_my_job_is_prefix_small_en() {
        // F2, turn a647afb8, small.en era.
        let (out, removed) = strip_wakeword("my job is resume.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("resume.".to_string()));
        assert_eq!(removed.as_deref(), Some("my job is"));
    }

    #[test]
    fn fuzzy_strips_my_job_is_prefix_with_trailing_command() {
        // F3, turn 8371d0e1, small.en era.
        let (out, removed) = strip_wakeword("my job is resume playing.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("resume playing.".to_string()));
        assert!(removed.is_some());
    }

    #[test]
    fn fuzzy_strips_great_jarvis_prefix() {
        // F7, turn 0b15e7a1, small.en era.
        let (out, removed) = strip_wakeword("great jarvis, increased volume.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("increased volume.".to_string()));
        assert!(removed.is_some());
    }

    #[test]
    fn fuzzy_strips_great_jarvis_play_radio_4() {
        let (out, removed) = strip_wakeword("great jarvis, play radio 4.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4.".to_string()));
        assert!(removed.is_some());
    }

    #[test]
    fn fuzzy_strips_great_jarvis_pause_no_comma() {
        let (out, removed) = strip_wakeword("great jarvis pause.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("pause.".to_string()));
        assert!(removed.is_some());
    }

    #[test]
    fn fuzzy_strips_good_job_prefix_at_least() {
        let (out, removed) = strip_wakeword("good job, it was a play radio 4.", DEFAULT_PATTERN);
        assert_eq!(
            out,
            StripOutcome::Stripped("it was a play radio 4.".to_string())
        );
        assert!(removed.is_some());
    }

    #[test]
    fn fuzzy_strips_your_job_is_prefix_medium_en() {
        // F7, turn 0b15e7a1, medium.en era (bump-asr-to-medium-en bench).
        let (out, removed) = strip_wakeword("your job is increase volume.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("increase volume.".to_string()));
        assert!(removed.is_some());
    }

    #[test]
    fn fuzzy_strips_the_day_job_is_prefix_medium_en() {
        // F3, turn 8371d0e1, medium.en era.
        let (out, removed) = strip_wakeword("the day job is resume playing.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("resume playing.".to_string()));
        assert!(removed.is_some());
    }

    // large-v3 with the example-command initial prompt glues the prompt's
    // last sentence ("Thank you.") onto a clipped "ey jarvis": measured
    // 2026-11-01 on 676 labelled prod commands
    // (.scratch/asr-prod-corpus-eval/01-design.md).
    #[test]
    fn fuzzy_strips_thank_you_jarvis_prefix_large_v3() {
        for (heard, command) in [
            ("thank you jarvis stop.", "stop."),
            ("thank you jarvis, play radio 4.", "play radio 4."),
            ("thank you, jarvis, volume down.", "volume down."),
        ] {
            let (out, removed) = strip_wakeword(heard, DEFAULT_PATTERN);
            assert_eq!(out, StripOutcome::Stripped(command.to_string()), "{heard:?}");
            assert!(removed.is_some(), "{heard:?}");
        }
    }

    #[test]
    fn fuzzy_leaves_thank_you_without_jarvis_alone() {
        assert_eq!(strip_fuzzy_wake_prefix("thank you."), None);
        assert_eq!(strip_fuzzy_wake_prefix("thank you for the music"), None);
    }

    // NOTE: F2/medium.en's "play jarvis resume." rendering is NOT covered
    // by a `play jarvis` table entry — that entry was rejected in review
    // (see the REJECTED-entry comment on `FUZZY_WAKE_PREFIXES`) because it
    // regressed the legitimate command "play jarvis cocker" (Pulp). The
    // negative tests below (`fuzzy_does_not_strip_play_jarvis_*`) lock that
    // decision in.

    #[test]
    fn fuzzy_prefix_only_transcript_is_stripped_empty() {
        let (out, removed) = strip_wakeword("my job is.", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::StrippedEmpty);
        assert!(removed.is_some());
    }

    #[test]
    fn fuzzy_does_not_mangle_similar_words_mid_utterance() {
        // Negative: the fuzzy pass must not eat content-initial "play" just
        // because later words resemble a table entry ("my job is" appears
        // mid-utterance here). Test the fuzzy component directly: the
        // existing (pre-issue-03) regex pass separately has its own
        // find-last-match, non-anchored "my"+j-word fallback that also
        // matches this transcript — that's a pre-existing regex behaviour
        // this issue does not touch, so it's out of scope here.
        assert_eq!(
            strip_fuzzy_wake_prefix("play the my job is done podcast"),
            None
        );
    }

    // --- rejected `play jarvis` entry (review blocker) ---------------------
    // A `&["play", "jarvis"]` entry would have covered the medium.en
    // rendering "play jarvis resume." (F2), but it regressed a legitimate
    // command: "play jarvis cocker" (Pulp) previously reached the LLM
    // verbatim (DEFAULT_PATTERN doesn't match it) and would have been
    // wrongly stripped to "cocker". The entry was dropped from
    // `FUZZY_WAKE_PREFIXES` entirely — these lock that in as a negative,
    // covering both the fuzzy component directly and the composed
    // `strip_wakeword` path the handler actually calls.

    #[test]
    fn fuzzy_does_not_strip_play_jarvis_artist_name() {
        assert_eq!(strip_fuzzy_wake_prefix("play jarvis cocker"), None);
        let (out, removed) = strip_wakeword("play jarvis cocker", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Missed);
        assert_eq!(removed, None);
    }

    #[test]
    fn fuzzy_does_not_strip_play_jarvis_artist_name_with_provider_suffix() {
        assert_eq!(
            strip_fuzzy_wake_prefix("play jarvis cocker on spotify"),
            None
        );
        let (out, removed) = strip_wakeword("play jarvis cocker on spotify", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Missed);
        assert_eq!(removed, None);
    }

    #[test]
    fn fuzzy_leaves_no_wake_residue_transcript_unchanged() {
        let (out, removed) = strip_wakeword("play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Missed);
        assert_eq!(removed, None);
    }

    #[test]
    fn fuzzy_falls_back_to_regex_when_no_table_entry_matches() {
        // "hey jarvis" is handled by the regex pass, not the fuzzy table —
        // strip_wakeword must still produce the regex outcome, with no
        // fuzzy flag.
        let (out, removed) = strip_wakeword("hey jarvis play radio 4", DEFAULT_PATTERN);
        assert_eq!(out, StripOutcome::Stripped("play radio 4".to_string()));
        assert_eq!(removed, None);
    }

    #[test]
    fn fuzzy_not_applied_for_follow_up_source() {
        // source=follow_up stays conservative (prod incident 2026-07-08,
        // `.scratch/voice-turn-mixup/01`) — the fuzzy table must never run
        // for follow-ups. Use table entries that have no "hey/hi/ok/okay/
        // ay/may/my"-prefix, so the *existing* follow_up regex (which does
        // conservatively strip "my <j-word>") can't confound the result:
        // if the fuzzy table were (wrongly) wired into follow_up, each of
        // these would strip; since it isn't, all three stay Missed.
        let cases = [
            "great jarvis, increased volume.",
            "your job is increase volume.",
            "good job, play radio 4.",
        ];
        for case in cases {
            let out = maybe_strip("follow_up", case, DEFAULT_PATTERN);
            assert_eq!(
                out,
                StripOutcome::Missed,
                "expected '{}' to be a miss for source=follow_up (fuzzy must not apply)",
                case
            );
        }
    }

    #[test]
    fn fuzzy_wake_prefix_entries_have_unique_first_words() {
        // Enforces the doc comment on `FUZZY_WAKE_PREFIXES`: every entry's
        // first word must be distinct, so match order can never change
        // which entry (if any) fires. Catches a future table edit that
        // silently breaks that invariant.
        let mut first_words: Vec<&str> = FUZZY_WAKE_PREFIXES.iter().map(|entry| entry[0]).collect();
        let before_dedup = first_words.len();
        first_words.sort_unstable();
        first_words.dedup();
        assert_eq!(
            first_words.len(),
            before_dedup,
            "FUZZY_WAKE_PREFIXES has two or more entries sharing a first word — \
             match order would then matter, breaking the documented invariant"
        );
    }
}
