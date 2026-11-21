//! Preferences plumbing — verifies the env-var → `ServerState`
//! → `WeatherClient` path. The unit-level `preferences.rs::tests`
//! cover file-parsing edge cases; this file covers the integration:
//! a non-default location in the file actually changes the
//! orchestrator's outbound open-meteo call.
//!
//! Covers §5.2 and §5.3 of the
//! [weather-skill task list](../../../openspec/changes/2026-05-13-weather-skill/tasks.md).

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const PROSE: &str = "Forecast prose (unused — we only assert the URL).";

// spec: weather-forecast/valid-preferences-file-overrides-the-default
#[tokio::test]
async fn server_state_threads_non_default_location_into_open_meteo() {
    let _guard = env_guard();
    let (open_meteo, captured_qs) = spawn_open_meteo_stub_capturing().await;
    let (ollama, _calls) = spawn_weather_ollama_stub("today", PROSE).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    // Write a Bern preferences JSON to a tempfile and point cfg at it.
    let prefs_path =
        std::env::temp_dir().join(format!("rb-prefs-bern-{}.json", uuid::Uuid::new_v4()));
    let prefs_body = json!({
        "version": 1,
        "weather": {
            "location": {
                "name": "Bern",
                "lat": 46.9481,
                "lon": 7.4474
            }
        }
    });
    std::fs::write(&prefs_path, serde_json::to_string(&prefs_body).unwrap())
        .expect("write prefs file");

    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    cfg.preferences_path = prefs_path.clone();

    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);
    let (status, body) = post_say_text(app, "what's the weather today").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(body["result"]["location"], Value::String("Bern".into()));

    // Critical assertion: the open-meteo stub captured Bern's
    // coordinates in the outbound query string.
    let qs = captured_qs
        .lock()
        .expect("query string lock")
        .clone()
        .expect("open-meteo stub should have recorded a request");
    assert!(qs.contains("latitude=46.9481"), "qs missing Bern lat: {qs}");
    assert!(qs.contains("longitude=7.4474"), "qs missing Bern lon: {qs}");

    // Tidy up.
    let _ = std::fs::remove_file(&prefs_path);
}

#[tokio::test]
async fn server_state_succeeds_when_preferences_path_missing() {
    // §5.3 — `ServerState::new` must not crash when the preferences
    // file is absent. The orchestrator falls back to the baked
    // Küsnacht default per `Preferences::load_or_default`.
    let _guard = env_guard();
    let nonexistent =
        std::env::temp_dir().join(format!("rb-prefs-missing-{}.json", uuid::Uuid::new_v4()));
    // Defensive: make sure it really is missing.
    if nonexistent.exists() {
        std::fs::remove_file(&nonexistent).expect("clean nonexistent path");
    }

    let mut cfg = test_config();
    cfg.preferences_path = nonexistent.clone();

    let state = ServerState::new(cfg).expect("ServerState must tolerate missing prefs file");
    // The loaded preferences should be the Küsnacht default.
    assert_eq!(state.preferences.weather.location.name, "Küsnacht");
    assert!((state.preferences.weather.location.lat - 47.31805).abs() < 1e-6);
    assert!((state.preferences.weather.location.lon - 8.58401).abs() < 1e-6);
}
