//! `ServerState` / `ResolvedCommand` fixtures for the weather skill's
//! channel-dispatch tests.

use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use std::sync::Arc;

use crate::config::Config;
use crate::server::ServerState;

pub(super) fn test_config(satellite_url: String) -> Config {
    Config {
        dry_run: false,
        satellite_url,
        wake_phrase_strip_regex: String::new(),
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-weather-channel-test-picker-weights.json",
        ),
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/radiobox-weather-channel-test-spotify-token.json",
        ),
        ..Config::test_default()
    }
}

pub(super) fn build_state(satellite_url: String, open_meteo_url: &str) -> Arc<ServerState> {
    let mut cfg = test_config(satellite_url);
    cfg.subsystems.open_meteo_base_url = open_meteo_url.to_string();
    // `ServerState::new` already returns `Arc<ServerState>`.
    ServerState::new(cfg).unwrap()
}

pub(super) fn weather_today_command() -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::WeatherQuery {
            horizon: "today".to_string(),
            location: None,
        },
        heard_text: "what's the weather".to_string(),
    }
}

/// Build a `ServerState` with both the Open-Meteo forecast and geocoding
/// base URLs pointing at mock servers.
pub(super) fn build_state_with_geocoder(
    satellite_url: String,
    open_meteo_url: &str,
    geocoder_url: &str,
) -> Arc<ServerState> {
    let mut cfg = test_config(satellite_url);
    cfg.subsystems.open_meteo_base_url = open_meteo_url.to_string();
    cfg.subsystems.open_meteo_geocoding_base_url = geocoder_url.to_string();
    ServerState::new(cfg).unwrap()
}

pub(super) fn weather_command_with_location(name: &str) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::WeatherQuery {
            horizon: "today".to_string(),
            location: Some(name.to_string()),
        },
        heard_text: format!("what's the weather in {name}"),
    }
}
