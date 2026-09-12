//! Entity resolution: map model-emitted human names (e.g. "Radio Four") to
//! canonical IDs via `radiobox-common`, with enough tolerance for transcription
//! noise. On-demand audio names pass through to the resolver's merged Tier 1 +
//! Tier 3 path without any local catalog gate.

use crate::types::{Command, ResolvedCommand, ResolvedPlayable, VoiceError};
use anyhow::Result;
use radiobox_common::stations;

/// Resolve a model-emitted station name to a canonical station ID.
///
/// Layer on top of `radiobox-common::stations::resolve_station` to handle
/// word-form digits ("Four" → "4"), leading "BBC", and leading articles.
pub fn resolve_station(name: &str) -> Option<&'static str> {
    let normalised = normalise_station(name);
    stations::resolve_station(&normalised).or_else(|| stations::resolve_station(name))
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
        // On-demand audio: pass name through unchanged to the resolver's merged
        // Tier 1 + Tier 3 path; no local catalog gate here.
        Command::PlayAudio { name, episode, .. } => ResolvedPlayable::Audio { name, episode },
        // A listing question: no entity resolution here either — the
        // orchestrator's BBC skill runs the same candidate ranking the play
        // path does.
        Command::ListEpisodes { name, .. } => ResolvedPlayable::ListEpisodes { name },
        Command::Search { query, .. } => ResolvedPlayable::Search(query),
        Command::PlaybackControl { action, .. } => ResolvedPlayable::Playback(action),
        Command::NowPlaying { .. } => ResolvedPlayable::NowPlaying,
        // Shopping-list item passes through verbatim — orchestrator normalizes
        // before sending to WhatsApp.
        Command::AddToShoppingList { item, .. } => ResolvedPlayable::AddToShoppingList(item),
        // voice-timers — pass through to TimerService dispatch in the
        // orchestrator. No entity resolution needed: durations are
        // numeric, the rest are zero-arg verbs.
        Command::StartTimer { duration_secs, .. } => ResolvedPlayable::StartTimer { duration_secs },
        Command::CancelTimer { .. } => ResolvedPlayable::CancelTimer,
        Command::PauseTimer { .. } => ResolvedPlayable::PauseTimer,
        Command::ResumeTimer { .. } => ResolvedPlayable::ResumeTimer,
        Command::ExtendTimer { delta_secs, .. } => ResolvedPlayable::ExtendTimer { delta_secs },
        Command::QueryTimer { .. } => ResolvedPlayable::QueryTimer,
        Command::StopEverything { .. } => ResolvedPlayable::StopEverything,
        Command::WeatherQuery {
            horizon, location, ..
        } => ResolvedPlayable::WeatherQuery { horizon, location },
        Command::PlaySpotify {
            track,
            album,
            artist,
            playlist,
            show,
            genre,
            year,
            episode,
            query,
            ..
        } => ResolvedPlayable::PlaySpotify {
            track,
            album,
            artist,
            playlist,
            show,
            genre,
            year,
            episode,
            query,
        },
        // Maths — no entity resolution needed; orchestrator evaluates directly.
        Command::Calculate { expression, .. } => ResolvedPlayable::Calculate { expression },
        Command::Convert {
            value,
            from_unit,
            to_unit,
            ingredient,
            ..
        } => ResolvedPlayable::Convert {
            value,
            from_unit,
            to_unit,
            ingredient,
        },
        // Waste-collection — pass the (lower-cased) stream id through.
        // Orchestrator validates and dispatches.
        Command::WasteCollectionQuery { stream, .. } => ResolvedPlayable::WasteCollectionQuery {
            stream: stream.to_lowercase(),
        },
        // Lights — lower-case the canonical zone so the orchestrator's
        // alias map lookup is unambiguous regardless of how the LLM
        // capitalised it.
        Command::Help {
            topic, subtopic, ..
        } => ResolvedPlayable::Help { topic, subtopic },
        Command::ControlLightsZoneSet {
            zone,
            on,
            description,
            ..
        } => ResolvedPlayable::ControlLightsZoneSet {
            zone: zone.trim().to_lowercase(),
            on,
            // Keep the colour description verbatim (the orchestrator's
            // deterministic resolver normalises it); only the zone needs
            // case-folding for the alias lookup.
            description,
        },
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
    fn resolve_audio_passes_name_through() {
        let cmd = Command::PlayAudio {
            name: "the kitchen cabinet".to_string(),
            episode: None,
            heard_text: "play the kitchen cabinet".to_string(),
        };
        let r = resolve(cmd).unwrap();
        assert_eq!(
            r.playable,
            ResolvedPlayable::Audio {
                name: "the kitchen cabinet".to_string(),
                episode: None,
            }
        );
    }

    #[test]
    fn resolve_audio_passes_episode_selector_through() {
        let cmd = Command::PlayAudio {
            name: "More or Less".to_string(),
            episode: Some("previous".to_string()),
            heard_text: "play the previous More or Less".to_string(),
        };
        let r = resolve(cmd).unwrap();
        assert_eq!(
            r.playable,
            ResolvedPlayable::Audio {
                name: "More or Less".to_string(),
                episode: Some("previous".to_string()),
            }
        );
    }

    #[test]
    fn resolve_audio_curated_brand_passes_through_without_catalog_lookup() {
        // Curated brands (e.g. In Our Time) must no longer be gated by the
        // local catalog — the resolver's Tier 1 leg handles them.
        let cmd = Command::PlayAudio {
            name: "In Our Time".to_string(),
            episode: None,
            heard_text: "play In Our Time".to_string(),
        };
        let r = resolve(cmd).unwrap();
        assert_eq!(
            r.playable,
            ResolvedPlayable::Audio {
                name: "In Our Time".to_string(),
                episode: None,
            }
        );
    }
}
