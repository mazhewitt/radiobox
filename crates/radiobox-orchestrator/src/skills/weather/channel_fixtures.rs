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
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::env::temp_dir().join(format!(
            "radiobox-weather-channel-test-{}.json",
            uuid::Uuid::new_v4()
        )),
        satellite_url,
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: crate::config::AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir().join(format!(
            "radiobox-weather-channel-test-act-{}",
            uuid::Uuid::new_v4()
        )),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: String::new(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-weather-channel-test-prefs-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: crate::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-weather-channel-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/radiobox-weather-channel-test-spotify-token.json",
        ),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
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
