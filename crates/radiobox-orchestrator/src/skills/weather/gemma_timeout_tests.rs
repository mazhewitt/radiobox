//! Gemma prose timeout: when the Ollama `/api/chat` call outlasts the
//! 4 s prose bound, `dispatch_weather` stops waiting, speaks the
//! deterministic template and logs a timeout-specific WARN.
//!
//! Runs on the wall clock (not paused time): the open-meteo and TTS mocks
//! are real sockets, and auto-advancing a paused clock while they are in
//! flight would trip their client timeouts instead of the prose bound.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::routing::post;
use axum::{Json, Router};
use radiobox_voice::skill::IntentVia;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};

use super::channel_fixtures::{test_config, weather_today_command};
use super::channel_mocks::{canned_today_body, spawn, spawn_open_meteo, spawn_satellite_202};
use super::dispatch::dispatch_weather;
use crate::server::ServerState;
use crate::skills::{Channel, OrchestratorContext};

/// The template sentence `format::template_summary` renders for
/// `canned_today_body()` at the household default location.
fn expected_template(location: &str) -> String {
    format!("In {location} today, the high is 19 degrees, low 9, with mostly sunny.")
}

/// Ollama stub whose `/api/chat` never answers.
async fn spawn_hanging_ollama() -> String {
    let router = Router::new().route(
        "/api/chat",
        post(|| async {
            std::future::pending::<()>().await;
            Json(json!({}))
        }),
    );
    spawn(router).await
}

/// Piper stub: records every `/speak` text, answers success.
async fn spawn_piper() -> (String, Arc<Mutex<Vec<String>>>) {
    let spoken = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = spoken.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                let text = body["text"].as_str().unwrap_or_default().to_string();
                let chars = text.chars().count();
                tracked.lock().unwrap().push(text);
                Json(json!({
                    "success": true, "duration_ms": 1, "audio_out": "test",
                    "voice": "test", "chars": chars
                }))
            }
        }),
    );
    (spawn(router).await, spoken)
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

// spec: weather-forecast/gemma-timeout-falls-back-to-the-template
#[tokio::test]
async fn gemma_timeout_speaks_template_within_bound_and_warns_timeout() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (om_url, _om_count) = spawn_open_meteo(canned_today_body()).await;
    let ollama_url = spawn_hanging_ollama().await;
    let (piper_url, piper_spoken) = spawn_piper().await;

    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let mut state = ServerState::new(cfg).unwrap();
    // Point Gemma at the hanging stub; the HTTP client timeout (60 s) far
    // outlasts the 4 s prose bound, so only the bound can end the wait.
    let voice = VoiceConfig {
        ollama_base_url: ollama_url,
        request_timeout_secs: 60,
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
    let started = Instant::now();
    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("a Gemma timeout must not fail the dispatch");
    let elapsed = started.elapsed();
    drop(guard);
    let logs = String::from_utf8(buf.lock().unwrap().clone()).unwrap();

    // THEN: the user is not blocked beyond the 4 s bound.
    assert!(
        elapsed >= Duration::from_secs(4) && elapsed < Duration::from_millis(4800),
        "dispatch must give up on Gemma at the 4 s bound; took {elapsed:?}"
    );
    // AND: the template sentence is spoken instead.
    let template = expected_template(&location);
    assert_eq!(outcome.result["state"], "ok");
    assert_eq!(outcome.result["spoken"].as_str(), Some(template.as_str()));
    assert_eq!(*piper_spoken.lock().unwrap(), vec![template.clone()]);
    // AND: the WARN identifies the timeout case (not the generic failure).
    assert!(
        logs.contains("WARN") && logs.contains("weather: Gemma prose call timed out, using template"),
        "expected the timeout WARN; logs:\n{logs}"
    );
    assert!(
        !logs.contains("Gemma prose call failed"),
        "the timeout must not log the generic failure WARN; logs:\n{logs}"
    );
}
