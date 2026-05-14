//! Spotify-corpus ASR transcript tolerance check
//! (add-spotify-playback task 10.6).
//!
//! For each Spotify entry in `sounds/manifest.toml`, transcribe the WAV
//! via a running asr-server and assert the word-error rate against the
//! manifest's `transcript` field is ≤ `MAX_WER`. Skipped unless
//! `RADIOBOX_ASR_URL` is set — start the laptop server with
//! `make asr-server-dev` first:
//!
//! ```bash
//! RADIOBOX_ASR_URL=http://127.0.0.1:8645 cargo test -p radiobox-asr-client \
//!     --test spotify_corpus_transcripts -- --nocapture
//! ```
//!
//! The Spotify corpus stresses ASR more than the BBC one because of
//! tricky artist names (e.g. "Charli XCX", "a-ha", "The Weeknd").
//! Tolerance is 0.35 — high enough to absorb a single substitution on
//! the artist token but tight enough to flag a wholesale mishearing.

use radiobox_asr_client::transcribe;
use serde::Deserialize;
use std::path::PathBuf;

const MAX_WER: f64 = 0.35;

#[derive(Debug, Deserialize)]
struct Manifest {
    #[serde(default, rename = "entry")]
    entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    file: String,
    tool: String,
    #[serde(default)]
    transcript: Option<String>,
}

fn manifest_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("sounds")
        .join("manifest.toml")
}

fn load_spotify_entries() -> Vec<Entry> {
    let raw = std::fs::read_to_string(manifest_path()).expect("read sounds/manifest.toml");
    let m: Manifest = toml::from_str(&raw).expect("parse manifest");
    m.entries
        .into_iter()
        .filter(|e| e.tool == "play_spotify" && e.transcript.is_some())
        .collect()
}

/// Word-error rate using a standard Levenshtein over normalised tokens.
/// Returns `errors / max(len(reference), 1)`.
fn wer(reference: &str, hypothesis: &str) -> f64 {
    let r: Vec<&str> = normalise_tokens(reference);
    let h: Vec<&str> = normalise_tokens(hypothesis);
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    let (rn, hn) = (r.len(), h.len());
    let mut prev: Vec<usize> = (0..=hn).collect();
    let mut curr: Vec<usize> = vec![0; hn + 1];
    for (i, rw) in r.iter().enumerate() {
        curr[0] = i + 1;
        for (j, hw) in h.iter().enumerate() {
            let cost = if rw == hw { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1) // deletion
                .min(curr[j] + 1) // insertion
                .min(prev[j] + cost); // substitution
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[hn] as f64 / rn as f64
}

fn normalise_tokens(s: &str) -> Vec<&str> {
    // Quirk: hyphens and apostrophes are joiners, not word breaks
    // — see `norm_owned` comment for the rationale. For the borrowed
    // variant we accept the simpler split (callers are tests-only).
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect()
}

// Owned-token normalisation tuned for the Spotify corpus.
// Artist names like "a-ha" tokenise differently between the manifest
// transcript (`"a-ha"` → [`a`, `ha`]) and the ASR output (`"aha"` →
// [`aha`]); a simple alphanumeric-split would charge two edits for a
// transcription that's semantically identical for Spotify search.
// Treat hyphens and apostrophes as joiners (drop them, no word break),
// then split everything else on non-alphanumerics.
fn norm_owned(s: &str) -> Vec<String> {
    let joined: String = s
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !matches!(c, '-' | '\''))
        .collect();
    joined
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

fn wer_owned(reference: &str, hypothesis: &str) -> f64 {
    let r = norm_owned(reference);
    let h = norm_owned(hypothesis);
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    let (rn, hn) = (r.len(), h.len());
    let mut prev: Vec<usize> = (0..=hn).collect();
    let mut curr: Vec<usize> = vec![0; hn + 1];
    for (i, rw) in r.iter().enumerate() {
        curr[0] = i + 1;
        for (j, hw) in h.iter().enumerate() {
            let cost = if rw == hw { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[hn] as f64 / rn as f64
}

#[tokio::test]
async fn spotify_corpus_transcripts_within_tolerance() {
    let url = match std::env::var("RADIOBOX_ASR_URL") {
        Ok(u) => u,
        Err(_) => {
            eprintln!(
                "skipping: set RADIOBOX_ASR_URL to a running radiobox-asr-server to run \
                 (e.g. `make asr-server-dev` in another shell)"
            );
            return;
        }
    };

    let entries = load_spotify_entries();
    assert!(
        !entries.is_empty(),
        "no play_spotify entries with transcripts in sounds/manifest.toml"
    );

    let sounds_dir = manifest_path().parent().unwrap().to_path_buf();
    let mut failures = Vec::new();
    let mut totals = (0usize, 0.0f64); // (count, sum_wer)

    for entry in &entries {
        let reference = entry.transcript.as_deref().unwrap();
        let wav_path = sounds_dir.join(&entry.file);
        let wav = match std::fs::read(&wav_path) {
            Ok(b) => b,
            Err(e) => {
                failures.push(format!(
                    "[{}] read WAV failed: {e} (path={})",
                    entry.file,
                    wav_path.display()
                ));
                continue;
            }
        };

        let resp = match transcribe(&url, &wav, "spotify-corpus", 10_000).await {
            Ok(r) => r,
            Err(e) => {
                failures.push(format!("[{}] asr rpc failed: {e}", entry.file));
                continue;
            }
        };
        let rate = wer_owned(reference, &resp.transcript);
        totals.0 += 1;
        totals.1 += rate;
        eprintln!(
            "[{}] wer={:.2} ref={:?} hyp={:?}",
            entry.file, rate, reference, resp.transcript
        );
        if rate > MAX_WER {
            failures.push(format!(
                "[{}] WER {rate:.2} > {MAX_WER:.2}\n    ref: {reference:?}\n    hyp: {:?}",
                entry.file, resp.transcript
            ));
        }
    }

    if totals.0 > 0 {
        eprintln!(
            "spotify corpus: {}/{} within tolerance, mean WER = {:.3}",
            totals.0 - failures.len(),
            totals.0,
            totals.1 / totals.0 as f64
        );
    }

    assert!(
        failures.is_empty(),
        "Spotify ASR transcript drift:\n - {}",
        failures.join("\n - ")
    );
}

#[test]
fn wer_smoke() {
    // Identical → 0.
    assert!(wer("play radio 4", "play radio 4").abs() < 1e-9);
    // Single substitution → 1/3.
    let r = wer("play radio 4", "play radio five");
    assert!((r - 1.0 / 3.0).abs() < 1e-9, "got {r}");
    // Single deletion at end.
    let r = wer("play charli xcx on spotify", "play charli xcx on");
    assert!((r - 0.2).abs() < 1e-9, "got {r}");
    // Empty hypothesis → all reference words missing.
    let r = wer("play radio 4", "");
    assert!((r - 1.0).abs() < 1e-9, "got {r}");
    // Owned variant matches.
    assert!((wer_owned("Play Radio 4", "play radio 4")).abs() < 1e-9);
}

#[test]
fn manifest_loads_spotify_entries() {
    let entries = load_spotify_entries();
    assert!(
        entries.len() >= 7,
        "expected ≥7 play_spotify entries with transcripts; got {}",
        entries.len()
    );
    for e in &entries {
        let t = e.transcript.as_deref().unwrap();
        assert!(!t.trim().is_empty(), "{} has empty transcript", e.file);
    }
}
