//! Discards ASR transcripts that are only non-speech annotations (e.g.
//! Whisper emitting "(beep)" when the box hears its own listening tone).
//! Prod incident 2026-07-08, turn `6ca378f0-ea8a-4695-9b7d-7074770c8d76`:
//! the classifier routed a literal "(beep)" transcript to the bbc skill
//! at 0.97 confidence and the box spoke a 4s error over the radio.
//! See .scratch/voice-turn-mixup/02-non-speech-transcript-routed.md.
//! `wake_phrase.rs` handles the analogous wakeword-prefix-hallucination
//! case; this is the whole-transcript non-speech analogue.

use regex::Regex;

static ANNOTATION_RE: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(r"\([^)]*\)|\[[^\]]*\]").unwrap());

/// Outcome of scrubbing non-speech annotations from a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scrubbed {
    /// Real speech remains after removing any bracketed/parenthesised
    /// annotations, with whitespace normalised to single spaces.
    Kept(String),
    /// Nothing but non-speech annotations (and/or leftover punctuation)
    /// remained.
    Empty,
}

/// Remove `(...)` and `[...]` annotation segments from `transcript` and
/// classify what, if anything, remains as real speech.
pub fn scrub(transcript: &str) -> Scrubbed {
    // Fast path: no annotations at all — return the input as-is.
    if !ANNOTATION_RE.is_match(transcript) {
        return Scrubbed::Kept(transcript.to_string());
    }

    // Strip all `(...)` and `[...]` segments, collapse whitespace, trim.
    let cleaned = ANNOTATION_RE
        .replace_all(transcript, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    // After trimming, check if anything meaningful remains.
    // A punctuation-only residue (e.g. "." from "(door slams).") counts as empty.
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c.is_ascii_punctuation()) {
        Scrubbed::Empty
    } else {
        Scrubbed::Kept(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Empty (comment: prod incident 6ca378f0) ──────────────────────

    #[test]
    fn beep_is_empty() {
        assert_eq!(scrub("(beep)"), Scrubbed::Empty);
    }

    #[test]
    fn music_is_empty() {
        assert_eq!(scrub("(music)"), Scrubbed::Empty);
    }

    #[test]
    fn blank_audio_is_empty() {
        assert_eq!(scrub("[BLANK_AUDIO]"), Scrubbed::Empty);
    }

    #[test]
    fn double_beep_is_empty() {
        assert_eq!(scrub("(beep) (beep)"), Scrubbed::Empty);
    }

    #[test]
    fn door_slams_empty() {
        assert_eq!(scrub("(door slams)."), Scrubbed::Empty);
    }

    #[test]
    fn spaced_beep_empty() {
        assert_eq!(scrub(" (beep). "), Scrubbed::Empty);
    }

    // ── Kept (unchanged / stripped) ──────────────────────────────────

    #[test]
    fn plain_command_kept() {
        assert_eq!(
            scrub("play radio 4"),
            Scrubbed::Kept("play radio 4".to_string())
        );
    }

    #[test]
    fn leading_annotation_stripped() {
        assert_eq!(
            scrub("(beep) play radio 4"),
            Scrubbed::Kept("play radio 4".to_string())
        );
    }

    #[test]
    fn trailing_annotation_stripped() {
        assert_eq!(
            scrub("play radio 4 (music)"),
            Scrubbed::Kept("play radio 4".to_string())
        );
    }
}
