//! The geocoder hit's canonical name, not the user's spoken string, is
//! what the forecast carries (`Forecast.location_name`) and what the spoken
//! prose names. Each test forces the deterministic template (Ollama stub
//! answers 500), which renders `Forecast.location_name` verbatim, so the
//! prose observes the forecast's location name directly.

use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use radiobox_voice::skill::IntentVia;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};

use super::channel_fixtures::{build_state_with_geocoder, weather_command_with_location};
use super::channel_mocks::{
    canned_today_body, spawn, spawn_geocoder, spawn_open_meteo_capturing, spawn_satellite_202,
};
use super::clock::tests_now_hhmm;
use super::dispatch::dispatch_weather;
use crate::skills::{Channel, OrchestratorContext};

/// Ollama stub whose `/api/chat` always fails, so dispatch falls back to
/// the template built from `Forecast.location_name`.
async fn spawn_failing_ollama() -> String {
    let router = Router::new().route(
        "/api/chat",
        post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "down") }),
    );
    spawn(router).await
}

/// Dispatch a `/say` today-forecast for `spoken_name` against a geocoder
/// returning `geocode_body`; return (geocoder queries, open-meteo queries,
/// outcome result).
async fn dispatch_with_geocode(
    spoken_name: &str,
    geocode_body: Value,
) -> (Vec<String>, Vec<String>, Value) {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, geocoder_queries) = spawn_geocoder(geocode_body).await;
    let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
    let ollama_url = spawn_failing_ollama().await;
    let mut state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(VoiceConfig {
        ollama_base_url: ollama_url,
        ..VoiceConfig::default()
    });
    let ctx = OrchestratorContext::with_channel(state, Channel::Say);

    // Pin mid-afternoon so the Today horizon is served (no late-evening
    // fall-through); thread-local, so no other test sees it.
    tests_now_hhmm::set(15, 0);
    let outcome = dispatch_weather(&ctx, &weather_command_with_location(spoken_name), IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed");
    tests_now_hhmm::clear();

    let geo = geocoder_queries.lock().unwrap().clone();
    let om = om_queries.lock().unwrap().clone();
    (geo, om, outcome.result)
}

// spec: weather-forecast/canonical-name-corrects-asr-mistranscriptions-in-prose
#[tokio::test]
async fn fuzzy_geocode_hit_puts_canonical_name_in_forecast_and_prose() {
    let geocode_body = json!({"results": [
        {"name": "Lugano", "country_code": "CH", "latitude": 46.01, "longitude": 8.96}
    ]});
    let (geo, om, result) = dispatch_with_geocode("Loogarno", geocode_body).await;

    assert_eq!(geo.len(), 1, "geocoder queried once; got {geo:?}");
    assert!(
        geo[0].contains("Loogarno"),
        "geocoder must be queried with the spoken string; got {}",
        geo[0]
    );
    assert_eq!(om.len(), 1, "open-meteo called once; got {om:?}");
    assert!(
        om[0].contains("latitude=46.01"),
        "the in-bias CH Lugano hit must be fetched; got {}",
        om[0]
    );
    assert_eq!(result["state"], "ok");
    assert_eq!(result["location"], "Lugano", "served location is canonical");
    let spoken = result["spoken"].as_str().expect("spoken prose");
    assert!(
        spoken.starts_with("In Lugano today,"),
        "template prose renders Forecast.location_name, which must be \"Lugano\"; got {spoken}"
    );
    assert!(
        !spoken.contains("Loogarno"),
        "prose must not echo the mistranscription; got {spoken}"
    );
}

// spec: weather-forecast/global-fallback-when-no-result-is-in-the-bias-list
#[tokio::test]
async fn no_bias_match_falls_back_to_top_result_and_speaks_in_london() {
    let geocode_body = json!({"results": [
        {"name": "London", "country_code": "GB", "latitude": 51.51, "longitude": -0.13,
         "population": 9_000_000},
        {"name": "London", "country_code": "CA", "latitude": 42.98, "longitude": -81.23,
         "population": 400_000}
    ]});
    let (_geo, om, result) = dispatch_with_geocode("London", geocode_body).await;

    assert_eq!(om.len(), 1, "open-meteo called once; got {om:?}");
    assert!(
        om[0].contains("latitude=51.51"),
        "no in-bias result: the top (GB) result must be fetched; got {}",
        om[0]
    );
    assert!(
        !om[0].contains("latitude=42.98"),
        "must not pick results[1]; got {}",
        om[0]
    );
    assert_eq!(result["state"], "ok", "must not be geocode_failed");
    let spoken = result["spoken"].as_str().expect("spoken prose");
    assert!(
        spoken.starts_with("In London today,"),
        "prose must say \"in London\"; got {spoken}"
    );
    assert!(
        !spoken.contains("couldn't find"),
        "prose must not be the not-found template; got {spoken}"
    );
}
