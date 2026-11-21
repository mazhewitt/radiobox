//! Task group 7: per-query location override integration tests — the
//! geocoder is exercised end-to-end against a mocked open-meteo geocoding
//! endpoint, asserting interstitial/geocoder/open-meteo call shapes per
//! channel.

use radiobox_voice::skill::IntentVia;
use serde_json::json;

use super::channel_fixtures::{
    build_state_with_geocoder, weather_command_with_location, weather_today_command,
};
use super::channel_mocks::spawn_satellite_202;
use super::channel_mocks::{
    canned_today_body, geocode_empty_body, geocode_flims_body, spawn_geocoder, spawn_open_meteo,
    spawn_open_meteo_capturing, spawn_open_meteo_outside_icon_ch2,
};
use super::dispatch::dispatch_weather;
use crate::skills::{Channel, OrchestratorContext};

/// 7.2: Voice channel + location override fires interstitial, calls
/// geocoder once with name=Flims&count=5, then calls open-meteo with
/// the geocoded lat/lon. Outcome is state=ok with location=Flims.
#[tokio::test]
async fn voice_channel_location_fires_interstitial_geocoder_and_openmeteo_to_flims_coords() {
    let (sat_url, sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, geocoder_queries) = spawn_geocoder(geocode_flims_body()).await;
    let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_command_with_location("Flims");

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed for known location");

    // Satellite: exactly one call — the weather_fetching interstitial.
    let recorded = sat_calls.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec!["weather_fetching".to_string()],
        "Voice+location turn must fire exactly weather_fetching interstitial; got {recorded:?}"
    );

    // Geocoder: exactly one call, query contains name=Flims and count=5.
    let geo_qs = geocoder_queries.lock().unwrap().clone();
    assert_eq!(
        geo_qs.len(),
        1,
        "geocoder must be called exactly once; got {geo_qs:?}"
    );
    let geo_q = &geo_qs[0];
    assert!(
        geo_q.contains("name=Flims"),
        "geocoder query must include name=Flims; got: {geo_q}"
    );
    assert!(
        geo_q.contains("count=5"),
        "geocoder query must include count=5; got: {geo_q}"
    );

    // Open-meteo: exactly one call, with Flims lat/lon.
    let om_qs = om_queries.lock().unwrap().clone();
    assert_eq!(
        om_qs.len(),
        1,
        "open-meteo must be called exactly once; got {om_qs:?}"
    );
    let om_q = &om_qs[0];
    assert!(
        om_q.contains("latitude=46.83705"),
        "open-meteo query must include Flims latitude; got: {om_q}"
    );
    assert!(
        om_q.contains("longitude=9.28458"),
        "open-meteo query must include Flims longitude; got: {om_q}"
    );

    // Outcome envelope.
    assert_eq!(outcome.result["state"], "ok");
    assert_eq!(outcome.result["location"], "Flims");
    assert_eq!(outcome.activation_args["location"], "Flims");
}

/// 7.3: Unknown location triggers geocode-failed outcome. Open-meteo
/// is never called. Satellite gets exactly weather_fetching (tts is
/// disabled so dispatch_confirmation is a no-op).
// spec: weather-forecast/empty-geocoder-results-speak-the-not-found-template
// spec: weather-forecast/geocode-failure-does-not-fall-back-to-the-default-location
#[tokio::test]
async fn voice_channel_unknown_location_speaks_not_found_template_and_skips_openmeteo() {
    let (sat_url, sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, geocoder_queries) = spawn_geocoder(geocode_empty_body()).await;
    let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_command_with_location("Tweedlebumph");

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must return Ok on geocode failure");

    // Satellite: exactly weather_fetching (interstitial fired in
    // resolve_location_override; dispatch_confirmation is a no-op
    // because tts_enabled=false in test_config).
    let recorded = sat_calls.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec!["weather_fetching".to_string()],
        "on geocode failure satellite must only see weather_fetching; got {recorded:?}"
    );

    // Geocoder: one call.
    assert_eq!(
        geocoder_queries.lock().unwrap().len(),
        1,
        "geocoder must be called exactly once"
    );

    // Open-meteo: zero calls.
    assert_eq!(
        *om_count.lock().unwrap(),
        0,
        "open-meteo must NOT be called when geocoding fails"
    );

    // Outcome envelope.
    assert_eq!(outcome.result["state"], "geocode_failed");
    assert_eq!(outcome.result["location_requested"], "Tweedlebumph");
    assert_eq!(outcome.result["spoken"], "I couldn't find Tweedlebumph.");
    assert_eq!(outcome.activation_args["location"], "Tweedlebumph");
}

/// 7.4: Regression — no location on command → geocoder is never called.
#[tokio::test]
async fn voice_channel_no_location_does_not_call_geocoder() {
    let (sat_url, sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, geocoder_queries) = spawn_geocoder(geocode_flims_body()).await;
    let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_today_command();

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed for default location");

    // Satellite: weather_fetching interstitial fires for default-location path.
    let recorded = sat_calls.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec!["weather_fetching".to_string()],
        "no-location Voice turn must fire exactly weather_fetching; got {recorded:?}"
    );

    // Geocoder: zero calls (default location bypasses geocoder).
    let geo_qs = geocoder_queries.lock().unwrap().clone();
    assert!(
        geo_qs.is_empty(),
        "geocoder must NOT be called for a no-location command; got {geo_qs:?}"
    );

    // Open-meteo: hit at least once.
    assert!(
        *om_count.lock().unwrap() >= 1,
        "open-meteo must be hit for the default-location path"
    );

    assert_eq!(outcome.result["state"], "ok");
}

/// 7.5: Say channel + location override — geocoder and open-meteo called
/// serially, no satellite calls at all.
// spec: weather-forecast/say-channel-skips-the-interstitial-geocode-runs-serially
#[tokio::test]
async fn say_channel_with_location_calls_geocoder_and_openmeteo_serially_no_satellite() {
    let lugano_geocode = json!({"results": [
        {"name": "Lugano", "country_code": "CH", "latitude": 46.0037, "longitude": 8.9511}
    ]});
    let (sat_url, sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, geocoder_queries) = spawn_geocoder(lugano_geocode).await;
    let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Say);
    let cmd = weather_command_with_location("Lugano");

    let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed for Say+location");

    // Satellite: zero calls.
    let recorded = sat_calls.lock().unwrap().clone();
    assert!(
        recorded.is_empty(),
        "Say channel must NOT touch satellite; got {recorded:?}"
    );

    // Geocoder: exactly one call.
    assert_eq!(
        geocoder_queries.lock().unwrap().len(),
        1,
        "geocoder must be called exactly once"
    );

    // Open-meteo: exactly one call with Lugano lat/lon.
    let om_qs = om_queries.lock().unwrap().clone();
    assert_eq!(
        om_qs.len(),
        1,
        "open-meteo must be called exactly once; got {om_qs:?}"
    );
    let om_q = &om_qs[0];
    assert!(
        om_q.contains("latitude=46.0037"),
        "open-meteo query must include Lugano latitude; got: {om_q}"
    );
    assert!(
        om_q.contains("longitude=8.9511"),
        "open-meteo query must include Lugano longitude; got: {om_q}"
    );
}

/// weather-non-swiss-location/01: Madrid is outside the ICON-CH2 domain.
/// The pinned request's no-data 400 falls back to an unpinned request and
/// the turn speaks a forecast, not the error template.
#[tokio::test]
async fn location_outside_icon_ch2_domain_is_served_by_the_default_model() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let madrid = json!({"results": [
        {"name": "Madrid", "country_code": "ES", "latitude": 40.4165, "longitude": -3.7026}
    ]});
    let (geocoder_url, _geo) = spawn_geocoder(madrid).await;
    let (om_url, om_queries) = spawn_open_meteo_outside_icon_ch2(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Say);
    let cmd = weather_command_with_location("Madrid");

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed");

    assert_eq!(outcome.result["state"], "ok", "got {:?}", outcome.result);
    assert_eq!(outcome.result["location"], "Madrid");
    let om_qs = om_queries.lock().unwrap().clone();
    assert!(
        om_qs.iter().any(|q| !q.contains("models=")),
        "an unpinned request must have served the forecast; got {om_qs:?}"
    );
}
