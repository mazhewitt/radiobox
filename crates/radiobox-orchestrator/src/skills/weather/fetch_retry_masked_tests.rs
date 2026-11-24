//! open-meteo first-attempt transient failure masked by the retry: the
//! first forecast request answers 503, the retry answers 200, and the
//! Voice turn speaks the normal (Gemma-composed) forecast prose with no
//! WARN logged for the swallowed failure.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_voice::skill::IntentVia;
use radiobox_voice::VoiceConfig;
use serde_json::json;

use super::channel_fixtures::{test_config, weather_today_command};
use super::channel_mocks::{canned_today_body, spawn, spawn_piper, spawn_satellite_202};
use super::dispatch::dispatch_weather;
use crate::server::ServerState;
use crate::skills::{Channel, OrchestratorContext};

const GEMMA: &str = "A bright, mild day ahead with plenty of sun.";

/// open-meteo stand-in: the first request answers 503, every later one
/// answers the canned Today forecast. Counts requests.
async fn spawn_open_meteo_503_then_ok() -> (String, Arc<AtomicUsize>) {
    let attempts = Arc::new(AtomicUsize::new(0));
    let tracked = attempts.clone();
    let router = Router::new().route(
        "/v1/forecast",
        get(move || {
            let tracked = tracked.clone();
            async move {
                if tracked.fetch_add(1, Ordering::SeqCst) == 0 {
                    return (StatusCode::SERVICE_UNAVAILABLE, "transient").into_response();
                }
                Json(canned_today_body()).into_response()
            }
        }),
    );
    (spawn(router).await, attempts)
}

async fn spawn_ollama_answering() -> String {
    let router = Router::new().route(
        "/api/chat",
        post(|| async {
            Json(json!({"message": {"role": "assistant", "content": GEMMA}, "done": true}))
        }),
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

// spec: weather-forecast/first-attempt-transient-failure-is-masked-by-the-retry
#[tokio::test]
async fn first_fetch_503_is_masked_by_retry_and_normal_prose_is_spoken_without_warn() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (om_url, om_attempts) = spawn_open_meteo_503_then_ok().await;
    let (piper_url, piper_spoken) = spawn_piper().await;

    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let mut state = ServerState::new(cfg).unwrap();
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(VoiceConfig {
        ollama_base_url: spawn_ollama_answering().await,
        ..VoiceConfig::default()
    });
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);

    let buf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_writer(Capture(buf.clone()))
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let outcome = dispatch_weather(&ctx, &weather_today_command(), IntentVia::Llm)
        .await
        .expect("dispatch_weather succeeds");
    drop(guard);
    let logs = String::from_utf8(buf.lock().unwrap().clone()).unwrap();

    // WHEN: the first attempt failed and the retry succeeded (a late-evening
    // Tomorrow refetch, if the wall clock triggers one, adds a third).
    assert!(om_attempts.load(Ordering::SeqCst) >= 2, "first attempt + retry");

    // THEN: fetch returned Ok(Forecast) — the turn took the ok branch with
    // a forecast attached, not the fetch_failed template.
    assert_eq!(outcome.result["state"], "ok", "result: {}", outcome.result);
    assert!(outcome.result["forecast"].is_object(), "result: {}", outcome.result);

    // AND: the user hears the normal forecast prose.
    assert_eq!(outcome.result["spoken"].as_str(), Some(GEMMA));
    assert_eq!(*piper_spoken.lock().unwrap(), vec![GEMMA.to_string()]);

    // AND: no WARN for the masked failure.
    assert!(!logs.contains("WARN"), "no WARN expected; logs:\n{logs}");
}
