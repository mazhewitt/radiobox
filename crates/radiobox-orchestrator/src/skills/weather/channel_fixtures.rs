//! `ServerState` / `ResolvedCommand` fixtures for the weather skill's
//! channel-dispatch tests, plus the env-var mutex that serialises the
//! `OPEN_METEO_*` base-URL overrides across concurrent test threads.

use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use std::sync::{Arc, Mutex, OnceLock};

use crate::config::Config;
use crate::server::ServerState;

/// `OPEN_METEO_BASE_URL` is a process-global env var; tests that need
/// to point it at a mock must hold this mutex across the
/// `ServerState::new` call so concurrent test threads don't race on
/// the env setting.
pub(super) fn env_mutex() -> &'static Mutex<()> {
    static M: OnceLock<Mutex<()>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(()))
}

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
    let _guard = env_mutex().lock().unwrap();
    std::env::set_var("OPEN_METEO_BASE_URL", open_meteo_url);
    // `ServerState::new` already returns `Arc<ServerState>`.
    let state = ServerState::new(test_config(satellite_url)).unwrap();
    std::env::remove_var("OPEN_METEO_BASE_URL");
    state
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

/// Build a `ServerState` with both `OPEN_METEO_BASE_URL` and
/// `OPEN_METEO_GEOCODING_BASE_URL` pointing at mock servers. The env
/// mutex is held for the whole region so concurrent test threads don't
/// race on the env vars.
pub(super) fn build_state_with_geocoder(
    satellite_url: String,
    open_meteo_url: &str,
    geocoder_url: &str,
) -> Arc<ServerState> {
    let _guard = env_mutex().lock().unwrap();
    std::env::set_var("OPEN_METEO_BASE_URL", open_meteo_url);
    std::env::set_var("OPEN_METEO_GEOCODING_BASE_URL", geocoder_url);
    let state = ServerState::new(test_config(satellite_url)).unwrap();
    std::env::remove_var("OPEN_METEO_BASE_URL");
    std::env::remove_var("OPEN_METEO_GEOCODING_BASE_URL");
    state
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
