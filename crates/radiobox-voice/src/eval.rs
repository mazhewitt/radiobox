//! Evaluation harness: run a manifest of WAV recordings through `intent()`
//! and report per-file / per-tool pass rates.
//!
//! The manifest format is deliberately small. Each entry names a file (relative
//! to the manifest's directory), the expected tool, the expected entity, and
//! optionally a ground-truth transcript used to flag encoder divergence.
//!
//! ```toml
//! [[entry]]
//! file = "live-radio/play-radio-4.wav"
//! tool = "play_live_radio"
//! entity = "bbc_radio_fourfm"
//! transcript = "play Radio 4"
//!
//! [[entry]]
//! file = "playback-control/pause.wav"
//! tool = "playback_control"
//! action = "pause"
//! transcript = "pause"
//! ```

use crate::types::{Input, PlaybackAction, ResolvedPlayable, VoiceConfig};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Clone)]
pub struct Manifest {
    #[serde(default, rename = "entry")]
    pub entries: Vec<Entry>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Entry {
    /// Path relative to the manifest's directory.
    pub file: String,
    /// Expected tool name (e.g. "play_live_radio", "playback_control").
    pub tool: String,
    /// Expected canonical entity ID (station or programme ID, free-text query,
    /// or free-text programme name). Mutually exclusive with `action`.
    #[serde(default)]
    pub entity: Option<String>,
    /// Expected playback action for `playback_control` entries.
    #[serde(default)]
    pub action: Option<String>,
    /// Ground-truth transcript for `heard_text` divergence checks.
    #[serde(default)]
    pub transcript: Option<String>,
    /// When true, the entry is expected to fail resolution (negative case).
    #[serde(default)]
    pub expect_unresolved: bool,
    /// Documents the expected resolver tier outcome for `play_audio` entries
    /// ("tier1" if the curated catalog should short-circuit, "tier3" if the
    /// merged search should fall through to ARIA, or "unknown_entity"). The
    /// eval harness records this in the manifest so adding/removing a curated
    /// brand later flips the assertion deliberately. Currently informational —
    /// the harness exercises voice intent only, not the resolver call chain.
    #[serde(default)]
    pub expected_tier: Option<String>,
    /// Expected verbatim episode-selector token for `play_audio` entries
    /// ("previous", "yesterday", "last saturday", …). When absent the
    /// harness ignores whatever the model produced for `episode`, so rows
    /// that predate the selector keep passing.
    #[serde(default)]
    pub episode: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FileResult {
    pub file: PathBuf,
    pub expected_tool: String,
    pub actual_tool: Option<String>,
    pub expected_entity: Option<String>,
    pub actual_entity: Option<String>,
    pub heard_text: Option<String>,
    pub transcript_divergence: Option<TranscriptDiff>,
    pub outcome: Outcome,
    pub elapsed_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    ToolMismatch,
    EntityMismatch,
    ExpectedUnresolvedButResolved,
    EpisodeMismatch,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct TranscriptDiff {
    pub ground_truth: String,
    pub heard: String,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub results: Vec<FileResult>,
}

impl Report {
    pub fn total(&self) -> usize {
        self.results.len()
    }

    pub fn passed(&self) -> usize {
        self.results
            .iter()
            .filter(|r| r.outcome == Outcome::Pass)
            .count()
    }

    /// Map results to [`crate::results::Case`]s for the JSONL writer.
    /// `entries` is the manifest the report was run from (same order);
    /// the input is the entry's transcript, else its file name.
    pub fn cases(&self, entries: &[Entry]) -> Vec<crate::results::Case> {
        self.results
            .iter()
            .zip(entries)
            .enumerate()
            .map(|(case, (r, e))| crate::results::Case {
                case,
                input: e.transcript.clone().unwrap_or_else(|| e.file.clone()),
                expected: r.expected_tool.clone(),
                actual: match &r.outcome {
                    Outcome::Error(msg) => format!("(error: {msg})"),
                    _ => r
                        .actual_tool
                        .clone()
                        .unwrap_or_else(|| "(no tool call)".to_string()),
                },
                pass: r.outcome == Outcome::Pass,
                latency_ms: r.elapsed_ms,
            })
            .collect()
    }

    pub fn per_tool(&self) -> Vec<(String, usize, usize)> {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for r in &self.results {
            let e = map.entry(r.expected_tool.clone()).or_default();
            e.1 += 1;
            if r.outcome == Outcome::Pass {
                e.0 += 1;
            }
        }
        map.into_iter().map(|(k, (p, t))| (k, p, t)).collect()
    }

    pub fn print(&self) {
        print!("{}", self.render());
    }

    /// The operator report `print` writes: pass rates, failures and
    /// transcript divergences.
    pub fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let total = self.total();
        let passed = self.passed();
        let pct = if total == 0 {
            0.0
        } else {
            100.0 * passed as f64 / total as f64
        };
        writeln!(out, "=== Voice eval report ===").unwrap();
        writeln!(out, "Total: {total}, Passed: {passed} ({pct:.1}%)").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "Per tool:").unwrap();
        for (tool, pass, total) in self.per_tool() {
            let pct = if total == 0 {
                0.0
            } else {
                100.0 * pass as f64 / total as f64
            };
            writeln!(out, "  {tool:<20} {pass}/{total} ({pct:.1}%)").unwrap();
        }
        let failures: Vec<_> = self
            .results
            .iter()
            .filter(|r| r.outcome != Outcome::Pass)
            .collect();
        if !failures.is_empty() {
            writeln!(out).unwrap();
            writeln!(out, "Failures:").unwrap();
            for r in &failures {
                writeln!(
                    out,
                    "  {} — {:?}\n    expected tool: {}, got: {:?}\n    expected entity: {:?}, got: {:?}\n    heard: {:?}",
                    r.file.display(),
                    r.outcome,
                    r.expected_tool,
                    r.actual_tool,
                    r.expected_entity,
                    r.actual_entity,
                    r.heard_text
                )
                .unwrap();
            }
        }
        let divergences: Vec<_> = self
            .results
            .iter()
            .filter(|r| r.transcript_divergence.is_some())
            .collect();
        if !divergences.is_empty() {
            writeln!(out).unwrap();
            writeln!(out, "Transcript divergences (not counted as failures):").unwrap();
            for r in &divergences {
                let d = r.transcript_divergence.as_ref().unwrap();
                writeln!(
                    out,
                    "  {} — ground truth {:?} vs heard {:?}",
                    r.file.display(),
                    d.ground_truth,
                    d.heard
                )
                .unwrap();
            }
        }
        out
    }
}

/// Load a TOML manifest from disk.
pub fn load_manifest(path: &Path) -> Result<Manifest> {
    let s = std::fs::read_to_string(path)
        .with_context(|| format!("reading manifest {}", path.display()))?;
    let m: Manifest =
        toml::from_str(&s).with_context(|| format!("parsing manifest {}", path.display()))?;
    if m.entries.is_empty() {
        bail!("manifest {} has no entries", path.display());
    }
    Ok(m)
}

/// Run the corpus described by `manifest` (loaded from `manifest_path`'s
/// directory), producing a report.
pub async fn run(manifest_path: &Path, cfg: &VoiceConfig) -> Result<Report> {
    let manifest = load_manifest(manifest_path)?;
    let base = manifest_path.parent().ok_or_else(|| {
        anyhow::anyhow!("manifest path has no parent: {}", manifest_path.display())
    })?;

    let mut results = Vec::with_capacity(manifest.entries.len());
    for entry in manifest.entries {
        let file = base.join(&entry.file);
        let result = run_one(&file, &entry, cfg).await;
        results.push(result);
    }

    Ok(Report { results })
}

async fn run_one(file: &Path, entry: &Entry, cfg: &VoiceConfig) -> FileResult {
    let started = std::time::Instant::now();

    let transcript = match entry.transcript.clone().filter(|t| !t.trim().is_empty()) {
        Some(t) => t,
        None => {
            return FileResult {
                file: file.to_path_buf(),
                expected_tool: entry.tool.clone(),
                actual_tool: None,
                expected_entity: entry.entity.clone(),
                actual_entity: None,
                heard_text: None,
                transcript_divergence: None,
                outcome: Outcome::Error(
                    "eval entry has no transcript; audio-only path removed".to_string(),
                ),
                elapsed_ms: started.elapsed().as_millis(),
            };
        }
    };
    let intent_result = crate::intent(Input::text(transcript), cfg).await;
    let elapsed_ms = started.elapsed().as_millis();

    match intent_result {
        Ok(resolved) => {
            let (actual_tool, actual_entity) = describe(&resolved.playable);
            let heard_text = resolved.heard_text.clone();

            // Handle the negative-case expectation: we expected unresolved.
            if entry.expect_unresolved {
                return FileResult {
                    file: file.to_path_buf(),
                    expected_tool: entry.tool.clone(),
                    actual_tool: Some(actual_tool),
                    expected_entity: entry.entity.clone(),
                    actual_entity,
                    heard_text: Some(heard_text),
                    transcript_divergence: diff(entry.transcript.as_deref(), &resolved.heard_text),
                    outcome: Outcome::ExpectedUnresolvedButResolved,
                    elapsed_ms,
                };
            }

            let outcome = outcome_for(
                entry,
                &actual_tool,
                actual_entity.as_deref(),
                episode_of(&resolved.playable).as_deref(),
            );

            FileResult {
                file: file.to_path_buf(),
                expected_tool: entry.tool.clone(),
                actual_tool: Some(actual_tool),
                expected_entity: entry.entity.clone(),
                actual_entity,
                heard_text: Some(heard_text.clone()),
                transcript_divergence: diff(entry.transcript.as_deref(), &heard_text),
                outcome,
                elapsed_ms,
            }
        }
        Err(err) => {
            if entry.expect_unresolved {
                // The pipeline errored as expected — that's a pass.
                FileResult {
                    file: file.to_path_buf(),
                    expected_tool: entry.tool.clone(),
                    actual_tool: None,
                    expected_entity: entry.entity.clone(),
                    actual_entity: None,
                    heard_text: None,
                    transcript_divergence: None,
                    outcome: Outcome::Pass,
                    elapsed_ms,
                }
            } else {
                FileResult {
                    file: file.to_path_buf(),
                    expected_tool: entry.tool.clone(),
                    actual_tool: None,
                    expected_entity: entry.entity.clone(),
                    actual_entity: None,
                    heard_text: None,
                    transcript_divergence: None,
                    outcome: Outcome::Error(format!("{err}")),
                    elapsed_ms,
                }
            }
        }
    }
}

/// Pure comparison of one entry against what the pipeline produced.
fn outcome_for(
    entry: &Entry,
    actual_tool: &str,
    actual_entity: Option<&str>,
    actual_episode: Option<&str>,
) -> Outcome {
    let tool_ok = actual_tool == entry.tool;
    let entity_ok = if entry.tool == "playback_control" {
        entry
            .action
            .as_deref()
            .zip(actual_entity)
            .map(|(a, b)| a == b)
            .unwrap_or(false)
    } else {
        match (entry.entity.as_deref(), actual_entity) {
            (Some(expected), Some(actual)) => {
                expected.eq_ignore_ascii_case(actual) || actual.eq_ignore_ascii_case(expected)
            }
            (None, None) => true, // e.g. now_playing
            _ => false,
        }
    };
    // An entry without `episode` says nothing about the field; only rows that
    // declare one are checked.
    let episode_ok = match entry.episode.as_deref() {
        None => true,
        Some(expected) => actual_episode
            .map(|actual| normalise(expected) == normalise(actual))
            .unwrap_or(false),
    };

    match (tool_ok, entity_ok, episode_ok) {
        (true, true, true) => Outcome::Pass,
        (false, _, _) => Outcome::ToolMismatch,
        (true, false, _) => Outcome::EntityMismatch,
        (true, true, false) => Outcome::EpisodeMismatch,
    }
}

/// The episode selector the pipeline extracted, if any.
fn episode_of(p: &ResolvedPlayable) -> Option<String> {
    match p {
        ResolvedPlayable::Audio { episode, .. } => episode.clone(),
        ResolvedPlayable::PlaySpotify { episode, .. } => episode.clone(),
        _ => None,
    }
}

fn describe(p: &ResolvedPlayable) -> (String, Option<String>) {
    match p {
        ResolvedPlayable::LiveStation(id) => ("play_live_radio".into(), Some(id.clone())),
        ResolvedPlayable::Audio { name, .. } => ("play_audio".into(), Some(name.clone())),
        ResolvedPlayable::ListEpisodes { name } => ("list_episodes".into(), Some(name.clone())),
        ResolvedPlayable::Playback(a) => ("playback_control".into(), Some(action_str(*a).into())),
        ResolvedPlayable::NowPlaying => ("now_playing".into(), None),
        ResolvedPlayable::AddToShoppingList(item) => {
            ("add_to_shopping_list".into(), Some(item.clone()))
        }
        ResolvedPlayable::StartTimer { duration_secs } => {
            ("start_timer".into(), Some(duration_secs.to_string()))
        }
        ResolvedPlayable::CancelTimer => ("cancel_timer".into(), None),
        ResolvedPlayable::PauseTimer => ("pause_timer".into(), None),
        ResolvedPlayable::ResumeTimer => ("resume_timer".into(), None),
        ResolvedPlayable::ExtendTimer { delta_secs } => {
            ("extend_timer".into(), Some(delta_secs.to_string()))
        }
        ResolvedPlayable::QueryTimer => ("query_timer".into(), None),
        ResolvedPlayable::StopEverything => ("stop_everything".into(), None),
        ResolvedPlayable::WeatherQuery { horizon, location } => {
            // Entity-string format for the eval corpus:
            // - `"<horizon>"` when the user did not name a place
            // - `"<horizon>|<location>"` when a per-query location was set
            // Corpus-replay manifests must follow the same convention.
            let arg = match location {
                Some(name) => format!("{horizon}|{name}"),
                None => horizon.clone(),
            };
            ("weather_query".into(), Some(arg))
        }
        ResolvedPlayable::PlaySpotify {
            track,
            album,
            artist,
            playlist,
            show,
            genre,
            year,
            // Episode is a selector, not a routing-target entity.
            episode: _,
            query,
        } => {
            let entity = track
                .clone()
                .or_else(|| album.clone())
                .or_else(|| artist.clone())
                .or_else(|| playlist.clone())
                .or_else(|| show.clone())
                .or_else(|| genre.clone())
                .or_else(|| year.clone())
                .or_else(|| query.clone());
            ("play_spotify".into(), entity)
        }
        ResolvedPlayable::Calculate { expression } => {
            ("calculate".into(), Some(expression.clone()))
        }
        ResolvedPlayable::Convert {
            value,
            from_unit,
            to_unit,
            ..
        } => (
            "convert".into(),
            Some(format!("{value} {from_unit} → {to_unit}")),
        ),
        ResolvedPlayable::WasteCollectionQuery { stream } => {
            ("waste_collection_query".into(), Some(stream.clone()))
        }
        ResolvedPlayable::ControlLightsZoneSet {
            zone,
            on,
            description,
        } => (
            "control_lights_zone_set".into(),
            Some(match description {
                Some(desc) => format!("{zone}|{desc}"),
                None => format!("{zone}|{}", if *on { "on" } else { "off" }),
            }),
        ),
        ResolvedPlayable::Help { topic, subtopic } => (
            "help".into(),
            match (topic, subtopic) {
                (Some(t), Some(s)) => Some(format!("{t}|{s}")),
                (Some(t), None) => Some(t.clone()),
                _ => None,
            },
        ),
    }
}

fn action_str(a: PlaybackAction) -> &'static str {
    match a {
        PlaybackAction::Pause => "pause",
        PlaybackAction::Resume => "resume",
        PlaybackAction::ResumeProvider(_) => "resume_provider",
        PlaybackAction::Stop => "stop",
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
        PlaybackAction::Restart => "restart",
        PlaybackAction::BackToLive => "back_to_live",
        PlaybackAction::VolumeUp => "volume_up",
        PlaybackAction::VolumeDown => "volume_down",
        PlaybackAction::SeekRelative { .. } => "seek_relative",
        PlaybackAction::VolumeSet(_) => "volume_set",
    }
}

fn diff(ground_truth: Option<&str>, heard: &str) -> Option<TranscriptDiff> {
    let gt = ground_truth?;
    if fuzzy_match(gt, heard) {
        None
    } else {
        Some(TranscriptDiff {
            ground_truth: gt.to_string(),
            heard: heard.to_string(),
        })
    }
}

fn fuzzy_match(a: &str, b: &str) -> bool {
    let na = normalise(a);
    let nb = normalise(b);
    na == nb
}

fn normalise(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio_entry(episode: Option<&str>) -> Entry {
        Entry {
            file: "play-the-previous-more-or-less.wav".into(),
            tool: "play_audio".into(),
            entity: Some("More or Less".into()),
            action: None,
            transcript: None,
            expect_unresolved: false,
            expected_tier: None,
            episode: episode.map(str::to_string),
        }
    }

    fn result(actual: Option<&str>, outcome: Outcome) -> FileResult {
        FileResult {
            file: "sounds/x.wav".into(),
            expected_tool: "play_audio".into(),
            actual_tool: actual.map(str::to_string),
            expected_entity: None,
            actual_entity: None,
            heard_text: None,
            transcript_divergence: None,
            outcome,
            elapsed_ms: 17,
        }
    }

    #[test]
    fn report_maps_to_result_cases() {
        let mut with_transcript = audio_entry(None);
        with_transcript.transcript = Some("play more or less".into());
        let report = Report {
            results: vec![
                result(Some("play_audio"), Outcome::Pass),
                result(Some("now_playing"), Outcome::ToolMismatch),
                result(None, Outcome::Error("boom".into())),
            ],
        };
        let entries = [with_transcript, audio_entry(None), audio_entry(None)];
        let cases = report.cases(&entries);
        assert_eq!(cases.len(), 3);
        assert_eq!(cases[0].input, "play more or less");
        assert_eq!(
            cases.iter().map(|c| c.case).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert!(cases[0].pass);
        assert_eq!(cases[0].latency_ms, 17);
        assert_eq!(cases[0].expected, "play_audio");
        assert_eq!(cases[1].input, "play-the-previous-more-or-less.wav");
        assert_eq!(cases[1].actual, "now_playing");
        assert!(!cases[1].pass);
        assert_eq!(cases[2].actual, "(error: boom)");
    }

    #[test]
    fn episode_row_passes_when_the_selector_matches() {
        let entry = audio_entry(Some("previous"));
        assert_eq!(
            outcome_for(&entry, "play_audio", Some("More or Less"), Some("previous")),
            Outcome::Pass
        );
    }

    #[test]
    fn episode_row_fails_when_the_selector_differs() {
        let entry = audio_entry(Some("previous"));
        assert_eq!(
            outcome_for(&entry, "play_audio", Some("More or Less"), Some("next")),
            Outcome::EpisodeMismatch
        );
        // Missing entirely is also a mismatch for a row that declares one.
        assert_eq!(
            outcome_for(&entry, "play_audio", Some("More or Less"), None),
            Outcome::EpisodeMismatch
        );
    }

    #[test]
    fn row_without_episode_ignores_the_field() {
        let entry = audio_entry(None);
        assert_eq!(
            outcome_for(&entry, "play_audio", Some("More or Less"), Some("previous")),
            Outcome::Pass
        );
        assert_eq!(
            outcome_for(&entry, "play_audio", Some("More or Less"), None),
            Outcome::Pass
        );
    }

    /// The manifest's bare-stepping row, scored against what the live model
    /// actually produced for "Play the one before" (2026-09-12): the bare
    /// phrase is a playback-control turn on the voice path, and the regex
    /// claim — not the model — turns it into a step.
    #[test]
    fn the_bare_stepping_row_passes_on_the_playback_control_extraction() {
        let entry = Entry {
            file: "play-the-one-before.wav".into(),
            tool: "playback_control".into(),
            entity: None,
            action: Some("previous".into()),
            transcript: Some("Play the one before".into()),
            expect_unresolved: false,
            expected_tier: None,
            episode: None,
        };
        assert_eq!(
            outcome_for(&entry, "playback_control", Some("previous"), None),
            Outcome::Pass
        );
        // A programme play for a bare phrase is the regression this row exists
        // to catch.
        assert_eq!(
            outcome_for(&entry, "play_audio", Some("the one"), Some("before")),
            Outcome::ToolMismatch
        );
    }

    #[test]
    fn episode_of_reads_the_audio_selector() {
        let p = ResolvedPlayable::Audio {
            name: "More or Less".into(),
            episode: Some("last saturday".into()),
        };
        assert_eq!(episode_of(&p).as_deref(), Some("last saturday"));
    }

    #[test]
    fn action_str_restart() {
        assert_eq!(action_str(PlaybackAction::Restart), "restart");
    }
}
