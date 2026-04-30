//! Entity resolution: map model-emitted human names (e.g. "Radio Four",
//! "Desert Island Disks") to canonical IDs via `radiobox-common`, with
//! enough tolerance for transcription noise.

use crate::types::{Command, ResolvedCommand, ResolvedPlayable, VoiceError};
use anyhow::Result;
use radiobox_common::{podcasts, stations};

/// Resolve a model-emitted station name to a canonical station ID.
///
/// Layer on top of `radiobox-common::stations::resolve_station` to handle
/// word-form digits ("Four" → "4"), leading "BBC", and leading articles.
pub fn resolve_station(name: &str) -> Option<&'static str> {
    let normalised = normalise_station(name);
    stations::resolve_station(&normalised).or_else(|| stations::resolve_station(name))
}

/// Resolve a model-emitted podcast name to a canonical programme ID.
pub fn resolve_podcast(name: &str) -> Option<&'static str> {
    // First try the common mapping's own normalisation.
    if let Some(id) = podcasts::resolve_podcast(name) {
        return Some(id);
    }
    // Common mis-transcription: "Desert Island Disks" (with a k) → "Discs".
    let patched = name.replace("Disks", "Discs").replace("disks", "discs");
    if patched != name {
        if let Some(id) = podcasts::resolve_podcast(&patched) {
            return Some(id);
        }
    }
    None
}

fn normalise_station(name: &str) -> String {
    let mut s = name.to_lowercase();
    // Strip filler tokens.
    for filler in &["bbc", "the", "station"] {
        s = s.replace(filler, "");
    }
    // Map spelled-out digits 1..6 to numerals (covers Radio One..Radio Six).
    let word_to_digit = [
        ("one", "1"),
        ("two", "2"),
        ("three", "3"),
        ("four", "4"),
        ("five", "5"),
        ("six", "6"),
    ];
    for (w, d) in word_to_digit {
        // Word-boundary replacement via surrounding spaces.
        let padded = format!(" {w} ");
        let padded_d = format!(" {d} ");
        s = format!(" {s} ")
            .replace(&padded, &padded_d)
            .trim()
            .to_string();
        // Also handle "five live" → "5live" (no space padding survives the trim above).
    }
    s
}

/// Resolve a [`Command`] into a [`ResolvedCommand`] — unresolved playable
/// entities produce a typed error.
pub fn resolve(cmd: Command) -> Result<ResolvedCommand> {
    let heard_text = cmd.heard_text().to_string();
    let playable = match cmd {
        Command::PlayLiveRadio { station, .. } => {
            let id = resolve_station(&station).ok_or(VoiceError::UnresolvedEntity {
                kind: "station",
                name: station.clone(),
                tool: "play_live_radio",
            })?;
            ResolvedPlayable::LiveStation(id.to_string())
        }
        Command::PlayPodcast { podcast, .. } => {
            // If we have a canonical ID for this podcast, use it. Otherwise
            // fall through to the free-text programme path — the user
            // doesn't know (or care about) our internal podcast/programme
            // distinction, so "Play The Archers" shouldn't error just
            // because we haven't added The Archers to the mapping yet.
            match resolve_podcast(&podcast) {
                Some(id) => ResolvedPlayable::Podcast(id.to_string()),
                None => ResolvedPlayable::Programme(podcast),
            }
        }
        // On-demand programmes: we don't have a canonical mapping yet — the
        // orchestrator's Tier-3 search handles it. Pass the name through.
        Command::PlayProgramme { programme, .. } => ResolvedPlayable::Programme(programme),
        Command::Search { query, .. } => ResolvedPlayable::Search(query),
        Command::PlaybackControl { action, .. } => ResolvedPlayable::Playback(action),
        Command::NowPlaying { .. } => ResolvedPlayable::NowPlaying,
    };

    Ok(ResolvedCommand {
        playable,
        heard_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn station_radio_four_word_form() {
        assert_eq!(resolve_station("Radio Four"), Some("bbc_radio_fourfm"));
    }

    #[test]
    fn station_bbc_prefix_stripped() {
        assert_eq!(resolve_station("BBC Radio 4"), Some("bbc_radio_fourfm"));
    }

    #[test]
    fn station_case_insensitive() {
        assert_eq!(resolve_station("RADIO 4"), Some("bbc_radio_fourfm"));
        assert_eq!(resolve_station("radio 4"), Some("bbc_radio_fourfm"));
    }

    #[test]
    fn station_word_digits() {
        assert_eq!(resolve_station("Radio One"), Some("bbc_radio_one"));
        assert_eq!(resolve_station("Radio Two"), Some("bbc_radio_two"));
        assert_eq!(resolve_station("Radio Three"), Some("bbc_radio_three"));
    }

    #[test]
    fn station_unknown() {
        assert_eq!(resolve_station("Station Xyzzy"), None);
    }

    #[test]
    fn podcast_known_variant() {
        assert_eq!(resolve_podcast("In Our Time"), Some("b006qykl"));
        assert_eq!(resolve_podcast("Desert Island Discs"), Some("b006qnmr"));
    }

    #[test]
    fn podcast_known_misspelling_disks() {
        assert_eq!(resolve_podcast("Desert Island Disks"), Some("b006qnmr"));
        assert_eq!(resolve_podcast("desert island disks"), Some("b006qnmr"));
    }

    #[test]
    fn podcast_unknown() {
        assert_eq!(resolve_podcast("Unknown Podcast"), None);
    }

    #[test]
    fn resolve_command_play_live_radio() {
        let cmd = Command::PlayLiveRadio {
            station: "Radio Four".to_string(),
            heard_text: "play Radio Four".to_string(),
        };
        let r = resolve(cmd).unwrap();
        assert_eq!(r.heard_text, "play Radio Four");
        assert_eq!(
            r.playable,
            ResolvedPlayable::LiveStation("bbc_radio_fourfm".to_string())
        );
    }

    #[test]
    fn resolve_command_unresolved_station_errors() {
        let cmd = Command::PlayLiveRadio {
            station: "Station Xyzzy".to_string(),
            heard_text: "play Station Xyzzy".to_string(),
        };
        let err = resolve(cmd).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Station Xyzzy"));
        assert!(msg.contains("play_live_radio"));
    }

    #[test]
    fn resolve_programme_passes_through() {
        let cmd = Command::PlayProgramme {
            programme: "Start the Week".to_string(),
            heard_text: "play Start the Week".to_string(),
        };
        let r = resolve(cmd).unwrap();
        assert_eq!(
            r.playable,
            ResolvedPlayable::Programme("Start the Week".to_string())
        );
    }
}
