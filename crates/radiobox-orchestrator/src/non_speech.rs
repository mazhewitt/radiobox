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

/// Prod incident 2026-11-11 16:31:53 (`.scratch/bbc-resume-after-pause/04`):
/// a ~1.3 s near-silent capture came back from Whisper as "the weeknd,
/// placebo, blur, daily mix, the weeknd, ..." (15 words, ~11.7 words/s,
/// a looping 4-token phrase) and started Spotify over a BBC programme.
/// A run of this many normalised tokens repeating marks a Whisper loop;
/// two-token repeats ("new york, new york") are real speech.
pub const LOOP_MIN_RUN_TOKENS: usize = 3;
/// How many non-overlapping occurrences of such a run make a loop.
pub const LOOP_MIN_OCCURRENCES: usize = 2;
/// Words per second of capture above which the transcript cannot have
/// been spoken (fast human speech is ~3-4 w/s; the incident was ~11.7).
pub const MAX_WORDS_PER_SECOND: f64 = 6.0;
/// Below this capture duration the rate check is skipped (too noisy).
pub const MIN_RATE_AUDIO_MS: u32 = 300;

/// Why [`looks_invented`] judged a transcript to be ASR invention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    RepetitionLoop,
    TooManyWordsForAudio,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::RepetitionLoop => "loop",
            Reason::TooManyWordsForAudio => "rate",
        }
    }
}

fn normalised_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

fn has_repetition_loop(tokens: &[String]) -> bool {
    let n = LOOP_MIN_RUN_TOKENS;
    if tokens.len() < n {
        return false;
    }
    for i in 0..=tokens.len() - n {
        let run = &tokens[i..i + n];
        let mut count = 1;
        let mut j = i + n;
        while j + n <= tokens.len() {
            if &tokens[j..j + n] == run {
                count += 1;
                j += n;
            } else {
                j += 1;
            }
        }
        if count >= LOOP_MIN_OCCURRENCES {
            return true;
        }
    }
    false
}

/// Duration in ms of a RIFF/WAVE body, from its `fmt ` byte rate and its
/// `data` chunk length (clamped to the bytes actually present, so a
/// streaming header with a placeholder size still measures the real audio).
/// `None` when the body does not parse as WAV — the invented-transcript
/// rate check is then skipped. The satellite's `capture_ms` form field is
/// NOT a duration: it is the configured window-1 cap (always 4000 in prod).
pub fn wav_duration_ms(wav: &[u8]) -> Option<u32> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let le32 = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let mut byte_rate: Option<u32> = None;
    let mut pos = 12usize;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let size = le32(&wav[pos + 4..pos + 8]) as usize;
        let body = pos + 8;
        if id == b"fmt " {
            if body + 12 > wav.len() {
                return None;
            }
            byte_rate = Some(le32(&wav[body + 8..body + 12]));
        } else if id == b"data" {
            let rate = byte_rate.filter(|r| *r > 0)?;
            let present = size.min(wav.len() - body) as u64;
            return u32::try_from(present * 1000 / rate as u64).ok();
        }
        // Chunks are word-aligned.
        pos = body.checked_add(size)?.checked_add(size & 1)?;
    }
    None
}

/// Pure invented-transcript guard. `text` is the stripped transcript;
/// `audio_ms` is the WHOLE capture duration (`None` = unknown, which
/// skips the rate check).
pub fn looks_invented(text: &str, audio_ms: Option<u32>) -> Option<Reason> {
    let tokens = normalised_tokens(text);
    if has_repetition_loop(&tokens) {
        return Some(Reason::RepetitionLoop);
    }
    if let Some(ms) = audio_ms {
        if ms >= MIN_RATE_AUDIO_MS {
            let rate = tokens.len() as f64 / (ms as f64 / 1000.0);
            if rate > MAX_WORDS_PER_SECOND {
                return Some(Reason::TooManyWordsForAudio);
            }
        }
    }
    None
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

    // ── looks_invented (.scratch/bbc-resume-after-pause/04) ──────────

    const INCIDENT: &str =
        "the weeknd, placebo, blur, daily mix, the weeknd, placebo, blur, daily mix, the weeknd,";

    #[test]
    fn incident_trips_loop() {
        assert_eq!(
            looks_invented(INCIDENT, Some(1280)),
            Some(Reason::RepetitionLoop)
        );
        assert_eq!(looks_invented(INCIDENT, None), Some(Reason::RepetitionLoop));
    }

    #[test]
    fn invented_negatives() {
        for (t, ms) in [
            ("play new york, new york", Some(1500)),
            ("play play it again", Some(1500)),
            ("skip, skip, skip", Some(1500)),
            ("volume up volume up", Some(1500)),
            ("the job is resumed.", Some(1200)),
            ("HR was resumed.", Some(1000)),
            (
                "play the latest episode of the infinite monkey cage from radio four please",
                Some(4500),
            ),
            ("play the news the news", Some(2000)),
        ] {
            assert_eq!(looks_invented(t, ms), None, "{t:?} @ {ms:?}");
        }
    }

    #[test]
    fn three_token_run_once_does_not_trip() {
        assert_eq!(looks_invented("play radio four now", None), None);
    }

    #[test]
    fn three_token_run_twice_trips_loop() {
        assert_eq!(
            looks_invented("a b c x a b c", None),
            Some(Reason::RepetitionLoop)
        );
    }

    #[test]
    fn overlapping_run_is_not_a_loop() {
        // "skip skip skip" appears at 0 and 1 only by overlap.
        assert_eq!(looks_invented("skip skip skip skip", None), None);
    }

    #[test]
    fn seven_words_in_one_second_trips_rate() {
        assert_eq!(
            looks_invented("one two three four five six seven", Some(1000)),
            Some(Reason::TooManyWordsForAudio)
        );
    }

    #[test]
    fn exactly_six_words_per_second_does_not_trip() {
        assert_eq!(
            looks_invented("one two three four five six", Some(1000)),
            None
        );
    }

    #[test]
    fn rate_skipped_when_duration_unknown_or_tiny() {
        let t = "one two three four five six seven";
        assert_eq!(looks_invented(t, None), None);
        assert_eq!(looks_invented("one two", Some(299)), None);
        assert_eq!(
            looks_invented("one two", Some(300)),
            Some(Reason::TooManyWordsForAudio)
        );
    }

    #[test]
    fn corpus_manifest_transcripts_never_trip() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sounds/manifest.toml");
        let raw = std::fs::read_to_string(path).expect("manifest");
        let doc: toml::Value = toml::from_str(&raw).expect("toml");
        let entries = doc["entry"].as_array().expect("entries");
        let mut n = 0;
        for e in entries {
            if let Some(t) = e.get("transcript").and_then(|v| v.as_str()) {
                n += 1;
                assert_eq!(looks_invented(t, None), None, "corpus row tripped: {t:?}");
            }
        }
        assert!(n > 30, "expected corpus rows, got {n}");
    }

    // ── wav_duration_ms ──────────────────────────────────────────────

    fn pcm16k_wav(total_bytes: usize) -> Vec<u8> {
        let data_len = (total_bytes - 44) as u32;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data_len).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&16_000u32.to_le_bytes());
        w.extend_from_slice(&32_000u32.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data_len.to_le_bytes());
        w.resize(total_bytes, 0);
        w
    }

    #[test]
    fn wav_duration_from_header() {
        assert_eq!(wav_duration_ms(&pcm16k_wav(44 + 32_000)), Some(1000));
        // The incident capture: 41 004 bytes ≈ 1.28 s.
        assert_eq!(wav_duration_ms(&pcm16k_wav(41_004)), Some(1280));
    }

    #[test]
    fn wav_duration_clamps_placeholder_data_size() {
        let mut w = pcm16k_wav(44 + 16_000);
        w[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(wav_duration_ms(&w), Some(500));
    }

    #[test]
    fn wav_duration_skips_extra_chunks() {
        let base = pcm16k_wav(44 + 32_000);
        let mut w = base[..36].to_vec();
        w.extend_from_slice(b"LIST");
        w.extend_from_slice(&3u32.to_le_bytes());
        w.extend_from_slice(b"abc\0"); // odd size + pad byte
        w.extend_from_slice(&base[36..]);
        assert_eq!(wav_duration_ms(&w), Some(1000));
    }

    #[test]
    fn wav_duration_none_for_non_wav() {
        assert_eq!(wav_duration_ms(b"RIFFfakeWAVE"), None);
        assert_eq!(wav_duration_ms(b""), None);
        assert_eq!(wav_duration_ms(b"not a wav at all, just text"), None);
        // data before fmt: no byte rate known.
        let mut w = b"RIFF\0\0\0\0WAVEdata".to_vec();
        w.extend_from_slice(&4u32.to_le_bytes());
        w.extend_from_slice(&[0; 4]);
        assert_eq!(wav_duration_ms(&w), None);
    }

    #[test]
    fn incident_wav_also_trips_rate_on_its_own() {
        // 16 words over the WAV's 1.28 s ≈ 12.5 w/s: the rate arm catches the
        // incident too, independent of the loop arm.
        let ms = wav_duration_ms(&pcm16k_wav(41_004));
        assert_eq!(
            looks_invented(
                "the weeknd placebo blur daily mix taylor swift dua lipa coldplay radiohead oasis pulp suede elbow muse",
                ms
            ),
            Some(Reason::TooManyWordsForAudio)
        );
    }
}
