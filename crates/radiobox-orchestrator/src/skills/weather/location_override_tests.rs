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

/// Geocoder mock that answers 503 on every request and records each
/// request's query string.
async fn spawn_geocoder_503() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::routing::get;
    let queries = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let tracked = queries.clone();
    let router = axum::Router::new().route(
        "/v1/search",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let tracked = tracked.clone();
            async move {
                tracked
                    .lock()
                    .unwrap()
                    .push(req.uri().query().unwrap_or("").to_string());
                (axum::http::StatusCode::SERVICE_UNAVAILABLE, "upstream down")
            }
        }),
    );
    (super::channel_mocks::spawn(router).await, queries)
}

#[derive(Clone)]
struct LogCapture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogCapture {
    type Writer = LogCapture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Geocoder 503s on the first attempt and again on the retry: the turn
/// speaks the not-found template, never calls open-meteo, and WARNs with
/// the geocoder's error chain.
// spec: weather-forecast/two-consecutive-http-failures-speak-the-not-found-template
#[tokio::test]
async fn geocoder_two_503s_speak_not_found_skip_openmeteo_and_warn_error_chain() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, geocoder_queries) = spawn_geocoder_503().await;
    let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_command_with_location("Lugano");

    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_writer(LogCapture(buf.clone()))
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("a geocoder HTTP failure must not fail the dispatch");
    drop(guard);
    let logs = String::from_utf8(buf.lock().unwrap().clone()).unwrap();

    // WHEN: both the first attempt and the retry hit the 503.
    assert_eq!(
        geocoder_queries.lock().unwrap().len(),
        2,
        "geocoder must be tried exactly twice (first attempt + retry)"
    );
    // THEN: the not-found template is the spoken response.
    assert_eq!(outcome.result["state"], "geocode_failed");
    assert_eq!(outcome.result["spoken"], "I couldn't find Lugano.");
    assert_eq!(outcome.reply_text.as_deref(), Some("I couldn't find Lugano."));
    // AND: open-meteo is never called.
    assert_eq!(
        *om_count.lock().unwrap(),
        0,
        "open-meteo must NOT be called when the geocoder fails"
    );
    // AND: a WARN carries the geocoder error chain (outer context + cause).
    let warn_line = logs
        .lines()
        .find(|l| l.contains("WARN") && l.contains("geocoder fetch failed"))
        .unwrap_or_else(|| panic!("expected the geocoder WARN; logs:\n{logs}"));
    assert!(
        warn_line.contains("geocoding 'Lugano'")
            && warn_line.contains("geocoding-api returned 503"),
        "WARN must carry the full geocoder error chain; got: {warn_line}"
    );
}

/// A successful override records the geocoder's canonical name, not the
/// spoken form, plus the requested horizon in activation_args.
// spec: weather-forecast/successful-per-query-override-records-canonical-name
#[tokio::test]
async fn successful_override_records_canonical_name_and_horizon() {
    let lugano_geocode = json!({"results": [
        {"name": "Lugano", "country_code": "CH", "latitude": 46.0037, "longitude": 8.9511}
    ]});
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (geocoder_url, _geo) = spawn_geocoder(lugano_geocode).await;
    let (om_url, _om) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Say);
    // Spoken form differs from the canonical one (ASR lower-cases it).
    let cmd = weather_command_with_location("lugano");

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed");

    assert_eq!(outcome.result["state"], "ok", "got {:?}", outcome.result);
    assert_eq!(outcome.result["location"], "Lugano");
    assert_eq!(outcome.activation_args["location"], "Lugano");
    assert_eq!(outcome.activation_args["horizon"], "today");
}

/// Waits (bounded) until `flag` is set; returns whether it was.
async fn wait_for(flag: &std::sync::atomic::AtomicBool) -> bool {
    use std::sync::atomic::Ordering;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if flag.load(Ordering::SeqCst) {
            return true;
        }
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    flag.load(Ordering::SeqCst)
}

/// Voice + location: the interstitial and the geocoder requests are on the
/// wire at the same time, and open-meteo is only hit after both returned.
// spec: weather-forecast/voice-channel-location-dispatch-overlaps-interstitial-and-geocode
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn voice_location_overlaps_interstitial_and_geocode_before_forecast() {
    use axum::routing::{get, post};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[derive(Default)]
    struct Wire {
        sat_started: AtomicBool,
        geo_started: AtomicBool,
        sat_saw_geo: AtomicBool,
        geo_saw_sat: AtomicBool,
        sat_done: AtomicBool,
        geo_done: AtomicBool,
        om_after_both: std::sync::Mutex<Vec<bool>>,
    }
    let wire = Arc::new(Wire::default());

    // Each handler marks itself in flight, then holds its response until
    // the other request is also in flight (bounded): a serial client would
    // leave the first handler waiting out the deadline alone.
    let w = wire.clone();
    let sat = axum::Router::new()
        .route(
            "/play-canned/:id",
            post(move || {
                let w = w.clone();
                async move {
                    w.sat_started.store(true, Ordering::SeqCst);
                    let saw = wait_for(&w.geo_started).await;
                    w.sat_saw_geo.store(saw, Ordering::SeqCst);
                    w.sat_done.store(true, Ordering::SeqCst);
                    axum::http::StatusCode::ACCEPTED
                }
            }),
        )
        .route("/cancel-ack", post(|| async { axum::http::StatusCode::ACCEPTED }));
    let sat_url = super::channel_mocks::spawn(sat).await;

    let w = wire.clone();
    let geo = axum::Router::new().route(
        "/v1/search",
        get(move || {
            let w = w.clone();
            async move {
                w.geo_started.store(true, Ordering::SeqCst);
                let saw = wait_for(&w.sat_started).await;
                w.geo_saw_sat.store(saw, Ordering::SeqCst);
                w.geo_done.store(true, Ordering::SeqCst);
                axum::Json(geocode_flims_body())
            }
        }),
    );
    let geocoder_url = super::channel_mocks::spawn(geo).await;

    let w = wire.clone();
    let body = Arc::new(canned_today_body());
    let om = axum::Router::new().route(
        "/v1/forecast",
        get(move || {
            let w = w.clone();
            let body = body.clone();
            async move {
                let both = w.sat_done.load(Ordering::SeqCst) && w.geo_done.load(Ordering::SeqCst);
                w.om_after_both.lock().unwrap().push(both);
                axum::Json((*body).clone())
            }
        }),
    );
    let om_url = super::channel_mocks::spawn(om).await;

    let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_command_with_location("Flims");

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed");

    // THEN: both calls overlapped on the wire.
    assert!(
        wire.sat_saw_geo.load(Ordering::SeqCst) && wire.geo_saw_sat.load(Ordering::SeqCst),
        "interstitial and geocoder requests must be in flight concurrently"
    );
    // AND: the forecast fetch began only after both had completed.
    let om_calls = wire.om_after_both.lock().unwrap().clone();
    assert!(
        !om_calls.is_empty() && om_calls.iter().all(|b| *b),
        "open-meteo must be called only after both calls completed; got {om_calls:?}"
    );
    assert_eq!(outcome.result["state"], "ok");
    assert_eq!(outcome.result["location"], "Flims");
}
