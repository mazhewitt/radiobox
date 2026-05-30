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

/// Documented exceptions where the Spotify claim regex is expected to
/// match a non-Spotify-tooled corpus entry. Empty today — when
/// "play-six-music-album.wav" was re-classified from `play_audio` to
/// `play_spotify` (the right routing for "play that album"), the last
/// known collision disappeared. Future additions need an inline
/// justification; the failure message instructs the human to either
/// rename the fixture, re-classify it, or extend this list.
fn allowed_collision(_file: &str) -> Option<&'static str> {
    None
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

/// add-spotify-podcasts task 6.1 — claim regex blast radius for the
/// `\bpodcast\b` keyword extension. Asserts that podcast-marked
/// utterances claim Spotify (so the regex-claim path picks them up
/// without needing the literal word `spotify`) AND that nearby
/// imperative forms (`show me ...`, `episode`, BBC's "podcaster"
/// substring) do NOT claim. This is the keyword-level regression net
/// for design D2.
#[test]
fn spotify_claim_covers_podcast_marker_without_stealing_imperatives() {
    let yes = [
        "play the podcast Hard Fork",
        "play the Hard Fork podcast",
        "play Pivot podcast on Spotify",
        "play in our time podcast",
        "podcast",                       // bare keyword
        "play the desert island discs podcast",
    ];
    let no = [
        // `show` and `episode` are intentionally absent from the
        // claim regex per D2: they false-match imperatives.
        "show me the weather",
        "show me the news",
        "show me what's on TV",
        "what's the next episode of the archers",
        "the latest episode aired today",
        // `podcaster` is a substring of `podcast` + `er` with no \b
        // break inside (both `t` and `e` are word chars), so
        // `\bpodcast\b` correctly skips it.
        "podcaster",
        "podcasting today",
    ];
    for u in yes {
        assert!(
            claim_regex_matches(u),
            "podcast positive case should claim: {u:?}"
        );
    }
    for u in no {
        assert!(
            !claim_regex_matches(u),
            "podcast negative case should NOT claim: {u:?}"
        );
    }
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
