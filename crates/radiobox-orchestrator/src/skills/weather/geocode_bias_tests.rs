//! 7.6: end-to-end coverage of the geocoder's country-bias list — which
//! candidate the weather dispatch ends up fetching a forecast for.

use radiobox_voice::skill::IntentVia;
use serde_json::json;

use super::channel_fixtures::{build_state_with_geocoder, weather_command_with_location};
use super::channel_mocks::{
    canned_today_body, spawn_geocoder, spawn_open_meteo_capturing, spawn_satellite_202,
};
use super::dispatch::dispatch_weather;
use crate::skills::{Channel, OrchestratorContext};

/// 7.6 Test A: bias list picks in-bias result (CH) over global-rank leader (GB).
/// Geocoder returns [{Flimston, GB, 51.6, -4.9}, {Flims, CH, 46.83, 9.28}].
/// Default bias includes CH so open-meteo is hit with 46.83, not 51.6.
// spec: weather-forecast/bias-hit-wins-over-a-higher-ranked-global-result
#[tokio::test]
async fn bias_list_e2e_picks_in_bias_over_global_rank() {
    let geocode_body = json!({"results": [
        {"name": "Flimston", "country_code": "GB", "latitude": 51.6, "longitude": -4.9},
        {"name": "Flims", "country_code": "CH", "latitude": 46.83, "longitude": 9.28}
    ]});
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, _geocoder_queries) = spawn_geocoder(geocode_body).await;
    let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_command_with_location("Flims");

    let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed");

    let om_qs = om_queries.lock().unwrap().clone();
    assert_eq!(
        om_qs.len(),
        1,
        "open-meteo must be called once; got {om_qs:?}"
    );
    let om_q = &om_qs[0];
    assert!(
        om_q.contains("latitude=46.83"),
        "bias must pick CH Flims (lat=46.83), not GB Flimston (lat=51.6); got: {om_q}"
    );
    assert!(
        !om_q.contains("latitude=51.6"),
        "bias must NOT pick GB Flimston; got: {om_q}"
    );
}

/// 7.6 Test B: when no result matches the bias list, results[0] is used.
/// Geocoder returns [{Springfield, US, 39.78, -89.65}, {Springfield, GB, 52.11, -2.05}].
/// Neither US nor GB is in the default bias [CH,DE,IT,FR,AT], so results[0] wins.
// spec: weather-forecast/global-fallback-for-new-york
#[tokio::test]
async fn bias_list_e2e_falls_back_to_results_0_when_no_match() {
    let geocode_body = json!({"results": [
        {"name": "Springfield", "country_code": "US", "latitude": 39.78, "longitude": -89.65},
        {"name": "Springfield", "country_code": "GB", "latitude": 52.11, "longitude": -2.05}
    ]});
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, _geocoder_queries) = spawn_geocoder(geocode_body).await;
    let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_command_with_location("Springfield");

    let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed");

    let om_qs = om_queries.lock().unwrap().clone();
    assert_eq!(
        om_qs.len(),
        1,
        "open-meteo must be called once; got {om_qs:?}"
    );
    let om_q = &om_qs[0];
    assert!(
        om_q.contains("latitude=39.78"),
        "no-bias-match must pick results[0] (US Springfield lat=39.78); got: {om_q}"
    );
    assert!(
        !om_q.contains("latitude=52.11"),
        "must NOT pick results[1] (GB Springfield); got: {om_q}"
    );
}
