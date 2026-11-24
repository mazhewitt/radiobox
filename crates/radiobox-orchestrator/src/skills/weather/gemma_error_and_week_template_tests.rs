//! Template fallbacks: a Gemma prose error (HTTP 500) speaks the Today
//! template with the generic-failure WARN, and the This-week template
//! ends "mostly dry." when no day reaches 1.0 mm of rain.

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use radiobox_voice::skill::IntentVia;
use radiobox_voice::VoiceConfig;

use super::channel_fixtures::{test_config, weather_today_command};
use super::channel_mocks::{
    canned_today_body, spawn, spawn_open_meteo, spawn_piper, spawn_satellite_202,
};
use super::dispatch::dispatch_weather;
use super::format::template_summary;
use crate::server::ServerState;
use crate::skills::{Channel, OrchestratorContext};
use crate::weather_client::{DayForecast, Forecast};

/// Ollama stub whose `/api/chat` always answers 500.
async fn spawn_failing_ollama() -> String {
    let router = Router::new().route(
        "/api/chat",
        post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
    );
    spawn(router).await
}

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

// spec: weather-forecast/gemma-error-falls-back-to-the-today-template
#[tokio::test]
async fn gemma_500_speaks_today_template_warns_failure_and_records_ok() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (om_url, _om_count) = spawn_open_meteo(canned_today_body()).await;
    let ollama_url = spawn_failing_ollama().await;
    let (piper_url, piper_spoken) = spawn_piper().await;

    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let mut state = ServerState::new(cfg).unwrap();
    let voice = VoiceConfig {
        ollama_base_url: ollama_url,
        ..VoiceConfig::default()
    };
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(voice);
    let location = state.preferences.weather.location.name.clone();

    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_today_command();

    let buf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_writer(Capture(buf.clone()))
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("a Gemma error must not fail the dispatch");
    drop(guard);
    let logs = String::from_utf8(buf.lock().unwrap().clone()).unwrap();

    // THEN: the Today template sentence is spoken.
    let template =
        format!("In {location} today, the high is 19 degrees, low 9, with mostly sunny.");
    assert_eq!(outcome.result["spoken"].as_str(), Some(template.as_str()));
    assert_eq!(*piper_spoken.lock().unwrap(), vec![template]);
    // AND: the generic failure WARN is logged.
    let warn_line = logs
        .lines()
        .find(|l| l.contains("weather: Gemma prose call failed, using template"))
        .unwrap_or_else(|| panic!("expected the failure WARN; logs:\n{logs}"));
    assert!(warn_line.contains("WARN"), "not at WARN: {warn_line}");
    // AND: the activation record's result.state is "ok".
    assert_eq!(outcome.result["state"], "ok");
}

fn week(precip: [f64; 5]) -> Forecast {
    let highs = [14.2, 17.6, 16.0, 15.1, 13.9];
    let lows = [6.4, 8.0, 7.7, 5.2, 9.1];
    Forecast {
        horizon: "this_week",
        location_name: "Zurich".to_string(),
        days: (0..5)
            .map(|i| DayForecast {
                date: format!("2026-05-{:02}", 20 + i),
                temp_max_c: highs[i],
                temp_min_c: lows[i],
                precipitation_mm: precip[i],
                weather_code: 3,
            })
            .collect(),
        current: None,
        hourly: None,
    }
}

// spec: weather-forecast/this-week-template-uses-the-dry-clause-when-all-days-are-dry
#[test]
fn this_week_template_with_all_days_dry_ends_mostly_dry() {
    let s = template_summary(&week([0.0, 0.9, 0.99, 0.0, 0.5]));
    assert!(s.ends_with("mostly dry."), "{s}");
    assert!(!s.contains("with rain on some days"), "{s}");
}
