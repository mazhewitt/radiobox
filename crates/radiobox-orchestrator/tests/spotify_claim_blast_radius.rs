//! Blast-radius check for the extended Spotify claim regex
//! (add-spotify-playback task 10.8).
//!
//! The original Spotify claim was `\bspotify\b` — by construction, it
//! couldn't false-positive on a BBC utterance (none mention Spotify).
//! Task 10.7 extended the regex to
//! `\b(spotify|album|track|artist|playlist)\b`, on the premise that
//! BBC's voice surface doesn't use those nouns. This test enforces
//! that premise empirically against the recorded corpus: for every
//! NON-Spotify entry in `sounds/manifest.toml`, neither the
//! `transcript` nor the `entity` field may trigger
//! `SpotifySkill::claim_regex_matches`. A new BBC programme name
//! containing `album` etc. would trip this test before the regression
//! reached the user.
//!
//! Plus a positive arm: every Spotify entry must trigger the regex.
//!
//! Offline. No Ollama, no resolver, no Spotify Web API.

use radiobox_orchestrator::skills::spotify::claim_regex_matches;
use serde::Deserialize;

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
    entity: Option<String>,
    #[serde(default)]
    transcript: Option<String>,
}

fn load_manifest() -> Manifest {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("sounds")
        .join("manifest.toml");
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read manifest at {}: {e}", path.display()));
    toml::from_str(&raw).expect("parse manifest")
}

/// Known collisions between the Spotify keyword set and the existing
/// non-Spotify corpus. Each entry is justified inline. New regressions
/// should NOT be added here without thinking — the failure message
/// instructs the human to either rename the fixture or revisit the
/// keyword extension. The allowlist exists to document deliberate
/// known cases that survive triage.
fn allowed_collision(file: &str) -> Option<&'static str> {
    match file {
        // "Play Six Music album" was added by an earlier change as a
        // contrived near-miss for the BBC live-station regex fast path
        // (`expect_unresolved = true`). It was already not resolving as
        // BBC before Spotify shipped; the LLM now emits a play_spotify
        // tool call instead. Spotify's fuzzy search on "Six Music
        // album" tends to find Lauren Laverne's recommendation or a
        // featured-album playlist — closer to what a user saying this
        // probably wants than a 404 from BBC catalogue search.
        "play-six-music-album.wav" => Some(
            "known near-miss fixture (expect_unresolved=true); Spotify \
             handles it at least as well as BBC did",
        ),
        _ => None,
    }
}

#[test]
fn spotify_claim_does_not_steal_any_non_spotify_corpus_entry() {
    let m = load_manifest();
    let mut failures = Vec::new();
    let mut allowed = Vec::new();
    for e in m.entries.iter().filter(|e| e.tool != "play_spotify") {
        let mut hits = Vec::new();
        if let Some(t) = e.transcript.as_deref() {
            if claim_regex_matches(t) {
                hits.push(format!("transcript={t:?}"));
            }
        }
        if let Some(ent) = e.entity.as_deref() {
            if claim_regex_matches(ent) {
                hits.push(format!("entity={ent:?}"));
            }
        }
        if !hits.is_empty() {
            if let Some(reason) = allowed_collision(&e.file) {
                allowed.push(format!("[{}] {} ({reason})", e.file, hits.join(", ")));
            } else {
                failures.push(format!("[{}] {}", e.file, hits.join(", ")));
            }
        }
    }
    if !allowed.is_empty() {
        eprintln!(
            "(documented allowlisted collisions — see `allowed_collision`):\n - {}",
            allowed.join("\n - ")
        );
    }
    assert!(
        failures.is_empty(),
        "Spotify keyword regex steals non-Spotify corpus entries:\n - {}\n\
         If a real BBC utterance lands here, either rename it, add it to \
         `allowed_collision` with a justification, or revisit the keyword \
         extension (see openspec/changes/add-spotify-playback/specs/\
         skill-routing/spec.md).",
        failures.join("\n - ")
    );
}

#[test]
fn spotify_claim_fires_on_every_play_spotify_entry() {
    let m = load_manifest();
    let mut failures = Vec::new();
    let mut count = 0usize;
    for e in m.entries.iter().filter(|e| e.tool == "play_spotify") {
        count += 1;
        let t = e
            .transcript
            .as_deref()
            .unwrap_or_else(|| panic!("[{}] play_spotify entry missing transcript", e.file));
        if !claim_regex_matches(t) {
            failures.push(format!(
                "[{}] transcript does NOT trigger Spotify claim: {t:?}",
                e.file
            ));
        }
    }
    assert!(count >= 7, "expected ≥7 play_spotify entries, got {count}");
    assert!(
        failures.is_empty(),
        "Spotify keyword regex misses play_spotify entries:\n - {}",
        failures.join("\n - ")
    );
}

/// Sanity: the bbc-keyword regex on the BBC skill doesn't fire on any
/// Spotify-corpus utterance. None of the Spotify WAVs mention "BBC",
/// so this is currently trivially true — but if a future fixture adds
/// one (e.g. "play BBC artist X on Spotify"), this test surfaces the
/// precedence ambiguity before it reaches production.
#[test]
fn bbc_keyword_does_not_fire_on_spotify_corpus() {
    let m = load_manifest();
    let bbc = regex::Regex::new(r"(?i)\bbbc\b").unwrap();
    let mut failures = Vec::new();
    for e in m.entries.iter().filter(|e| e.tool == "play_spotify") {
        if let Some(t) = e.transcript.as_deref() {
            if bbc.is_match(t) {
                failures.push(format!(
                    "[{}] play_spotify transcript contains `bbc` — BBC \
                     precedence would steal this turn: {t:?}",
                    e.file
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
