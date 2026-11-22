//! Entity resolution: map model-emitted human names (e.g. "Radio Four") to
//! canonical IDs via `radiobox-common`, with enough tolerance for transcription
//! noise. On-demand audio names pass through to the resolver's merged Tier 1 +
//! Tier 3 path without any local catalog gate.

use crate::types::{ParsedCommand, ResolvedCommand, ResolvedPlayable, VoiceError};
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

/// Resolve a [`ParsedCommand`] into a [`ResolvedCommand`] — unresolved
/// playable entities produce a typed error.
///
/// Entity resolution only: three variants do work, every other variant
/// passes through untouched (no entity resolution needed — on-demand audio
/// names go to the resolver's merged Tier 1 + Tier 3 path, timer durations
/// are already numeric, maths is evaluated by the orchestrator, …).
pub fn resolve(cmd: ParsedCommand) -> Result<ResolvedCommand> {
    let ParsedCommand {
        playable,
        heard_text,
    } = cmd;
    let playable = match playable {
        ResolvedPlayable::LiveStation(station) => {
            let id = resolve_station(&station).ok_or(VoiceError::UnresolvedEntity {
                kind: "station",
                name: station.clone(),
                tool: "play_live_radio",
                heard_text: heard_text.clone(),
            })?;
            ResolvedPlayable::LiveStation(id.to_string())
        }
        // Waste-collection — pass the (lower-cased) stream id through.
        // Orchestrator validates and dispatches.
        ResolvedPlayable::WasteCollectionQuery { stream } => {
            ResolvedPlayable::WasteCollectionQuery {
                stream: stream.to_lowercase(),
            }
        }
        // Lights — lower-case the canonical zone so the orchestrator's
        // alias map lookup is unambiguous regardless of how the LLM
        // capitalised it.
        ResolvedPlayable::ControlLightsZoneSet {
            zone,
            on,
            description,
        } => ResolvedPlayable::ControlLightsZoneSet {
            zone: zone.trim().to_lowercase(),
            on,
            // Keep the colour description verbatim (the orchestrator's
            // deterministic resolver normalises it); only the zone needs
            // case-folding for the alias lookup.
            description,
        },
        other => other,
    };

    Ok(ResolvedCommand {
        playable,
        heard_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PlaybackAction;

    // spec: speech-understanding/station-alias-resolves-correctly
    #[test]
    fn station_radio_four_word_form() {
        assert_eq!(resolve_station("Radio Four"), Some("bbc_radio_fourfm"));
    }

    // spec: speech-understanding/station-alias-resolves-correctly
    #[test]
    fn station_bbc_prefix_stripped() {
        assert_eq!(resolve_station("BBC Radio 4"), Some("bbc_radio_fourfm"));
    }

    // spec: speech-understanding/station-alias-resolves-correctly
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

    fn parsed(playable: ResolvedPlayable, heard_text: &str) -> ParsedCommand {
        ParsedCommand {
            playable,
            heard_text: heard_text.to_string(),
        }
    }

    #[test]
    fn resolve_command_play_live_radio() {
        let cmd = parsed(
            ResolvedPlayable::LiveStation("Radio Four".to_string()),
            "play Radio Four",
        );
        let r = resolve(cmd).unwrap();
        assert_eq!(r.heard_text, "play Radio Four");
        assert_eq!(
            r.playable,
            ResolvedPlayable::LiveStation("bbc_radio_fourfm".to_string())
        );
    }

    #[test]
    fn resolve_command_unresolved_station_errors() {
        let cmd = parsed(
            ResolvedPlayable::LiveStation("Station Xyzzy".to_string()),
            "play Station Xyzzy",
        );
        let err = resolve(cmd).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Station Xyzzy"));
        assert!(msg.contains("play_live_radio"));
    }

    /// The unresolved-station error is the spec'd, user-visible failure
    /// (`speech-understanding`: "Tool identified but entity cannot be
    /// resolved") — pinned byte-for-byte, typed fields included. The
    /// message carries the unresolved name AND the `heard_text`.
    // spec: speech-understanding/tool-identified-but-entity-cannot-be-resolved
    #[test]
    fn resolve_unresolved_station_error_is_byte_identical() {
        let err = resolve(parsed(
            ResolvedPlayable::LiveStation("Station Xyzzy".to_string()),
            "play Station Xyzzy",
        ))
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "could not resolve station 'Station Xyzzy' — model picked 'play_live_radio' but the \
             entity is not in our mapping (heard: 'play Station Xyzzy')"
        );
        match err.downcast_ref::<VoiceError>() {
            Some(VoiceError::UnresolvedEntity {
                kind,
                name,
                tool,
                heard_text,
            }) => {
                assert_eq!(heard_text, "play Station Xyzzy");
                assert_eq!(*kind, "station");
                assert_eq!(name, "Station Xyzzy");
                assert_eq!(*tool, "play_live_radio");
            }
            other => panic!("expected UnresolvedEntity, got {other:?}"),
        }
    }

    #[test]
    fn resolve_waste_stream_is_lowercased() {
        let r = resolve(parsed(
            ResolvedPlayable::WasteCollectionQuery {
                stream: "KARTON".to_string(),
            },
            "when is the cardboard",
        ))
        .unwrap();
        assert_eq!(r.heard_text, "when is the cardboard");
        assert_eq!(
            r.playable,
            ResolvedPlayable::WasteCollectionQuery {
                stream: "karton".to_string()
            }
        );
    }

    #[test]
    fn resolve_lights_zone_is_trimmed_and_lowercased_description_verbatim() {
        let r = resolve(parsed(
            ResolvedPlayable::ControlLightsZoneSet {
                zone: "  Kitchen ".to_string(),
                on: false,
                description: Some("Sea Green".to_string()),
            },
            "kitchen sea green",
        ))
        .unwrap();
        assert_eq!(r.heard_text, "kitchen sea green");
        assert_eq!(
            r.playable,
            ResolvedPlayable::ControlLightsZoneSet {
                zone: "kitchen".to_string(),
                on: false,
                description: Some("Sea Green".to_string()),
            }
        );
    }

    /// Every variant other than the three entity-resolution arms must come
    /// out of `resolve` exactly as it went in, heard_text included. The
    /// inputs deliberately carry mixed case and surrounding whitespace so a
    /// stray normalisation would show.
    fn assert_passes_through(playable: ResolvedPlayable) {
        let heard = "  Heard Text, Verbatim ";
        let r = resolve(parsed(playable.clone(), heard)).unwrap();
        assert_eq!(r.playable, playable);
        assert_eq!(r.heard_text, heard);
    }

    #[test]
    fn pass_through_audio() {
        assert_passes_through(ResolvedPlayable::Audio {
            name: " The Kitchen Cabinet ".to_string(),
            episode: Some("Previous".to_string()),
        });
    }

    #[test]
    fn pass_through_list_episodes() {
        assert_passes_through(ResolvedPlayable::ListEpisodes {
            name: " More Or Less ".to_string(),
        });
    }

    #[test]
    fn pass_through_playback() {
        assert_passes_through(ResolvedPlayable::Playback(PlaybackAction::SeekRelative {
            delta_s: -300,
        }));
    }

    #[test]
    fn pass_through_now_playing() {
        assert_passes_through(ResolvedPlayable::NowPlaying);
    }

    #[test]
    fn pass_through_add_to_shopping_list() {
        assert_passes_through(ResolvedPlayable::AddToShoppingList(
            " Spaghetti ".to_string(),
        ));
    }

    #[test]
    fn pass_through_start_timer() {
        assert_passes_through(ResolvedPlayable::StartTimer { duration_secs: 600 });
    }

    #[test]
    fn pass_through_cancel_timer() {
        assert_passes_through(ResolvedPlayable::CancelTimer);
    }

    #[test]
    fn pass_through_pause_timer() {
        assert_passes_through(ResolvedPlayable::PauseTimer);
    }

    #[test]
    fn pass_through_resume_timer() {
        assert_passes_through(ResolvedPlayable::ResumeTimer);
    }

    #[test]
    fn pass_through_extend_timer() {
        assert_passes_through(ResolvedPlayable::ExtendTimer { delta_secs: 300 });
    }

    #[test]
    fn pass_through_query_timer() {
        assert_passes_through(ResolvedPlayable::QueryTimer);
    }

    #[test]
    fn pass_through_stop_everything() {
        assert_passes_through(ResolvedPlayable::StopEverything);
    }

    #[test]
    fn pass_through_weather_query() {
        assert_passes_through(ResolvedPlayable::WeatherQuery {
            horizon: "tomorrow".to_string(),
            location: Some(" Flims ".to_string()),
        });
    }

    #[test]
    fn pass_through_play_spotify() {
        assert_passes_through(ResolvedPlayable::PlaySpotify {
            track: Some("Track".to_string()),
            album: Some("Album".to_string()),
            artist: Some("Artist".to_string()),
            playlist: Some("Playlist".to_string()),
            show: Some("Show".to_string()),
            genre: Some("Genre".to_string()),
            year: Some("1997".to_string()),
            episode: Some("Latest".to_string()),
            query: Some("Query".to_string()),
        });
    }

    #[test]
    fn pass_through_calculate() {
        assert_passes_through(ResolvedPlayable::Calculate {
            expression: " (20/100)*80 ".to_string(),
        });
    }

    #[test]
    fn pass_through_convert() {
        assert_passes_through(ResolvedPlayable::Convert {
            value: 1.5,
            from_unit: "Cup".to_string(),
            to_unit: "G".to_string(),
            ingredient: Some("Flour".to_string()),
        });
    }

    #[test]
    fn pass_through_help() {
        assert_passes_through(ResolvedPlayable::Help {
            topic: Some("Timers".to_string()),
            subtopic: Some(" Multiple ".to_string()),
        });
    }

    #[test]
    fn resolve_audio_passes_name_through() {
        let cmd = parsed(
            ResolvedPlayable::Audio {
                name: "the kitchen cabinet".to_string(),
                episode: None,
            },
            "play the kitchen cabinet",
        );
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
        let cmd = parsed(
            ResolvedPlayable::Audio {
                name: "More or Less".to_string(),
                episode: Some("previous".to_string()),
            },
            "play the previous More or Less",
        );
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
        let cmd = parsed(
            ResolvedPlayable::Audio {
                name: "In Our Time".to_string(),
                episode: None,
            },
            "play In Our Time",
        );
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
