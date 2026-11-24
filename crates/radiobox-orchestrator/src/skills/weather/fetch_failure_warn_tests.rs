//! open-meteo fetch failure after the retry: `dispatch_weather` logs one
//! WARN whose `err` field carries the full anyhow chain (top-level context
//! plus the underlying reqwest cause), then speaks the error template
//! without calling Gemma.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::routing::post;
use axum::{Json, Router};
use radiobox_voice::skill::IntentVia;
use radiobox_voice::VoiceConfig;
use serde_json::json;

use super::channel_fixtures::{test_config, weather_today_command};
use super::channel_mocks::{spawn, spawn_piper, spawn_satellite_202};
use super::dispatch::dispatch_weather;
use crate::server::ServerState;
use crate::skills::{Channel, OrchestratorContext};

/// open-meteo stand-in that accepts each TCP connection and closes it
/// at once, so every attempt fails inside reqwest. Counts connections.
async fn spawn_hangup_open_meteo() -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = accepted.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (format!("http://{addr}"), accepted)
}

/// Ollama stub that counts `/api/chat` calls.
async fn spawn_counting_ollama() -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let tracked = calls.clone();
    let router = Router::new().route(
        "/api/chat",
        post(move || {
            let tracked = tracked.clone();
            async move {
                tracked.fetch_add(1, Ordering::SeqCst);
                Json(json!({"message": {"role": "assistant", "content": "x"}, "done": true}))
            }
        }),
    );
    (spawn(router).await, calls)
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

// spec: weather-forecast/both-attempts-fail-and-the-error-chain-is-logged
#[tokio::test]
async fn both_fetch_attempts_fail_warns_full_err_chain_and_speaks_error_template() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (om_url, om_attempts) = spawn_hangup_open_meteo().await;
    let (ollama_url, ollama_calls) = spawn_counting_ollama().await;
    let (piper_url, piper_spoken) = spawn_piper().await;

    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let mut state = ServerState::new(cfg).unwrap();
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(VoiceConfig {
        ollama_base_url: ollama_url,
        ..VoiceConfig::default()
    });
    let location = state.preferences.weather.location.name.clone();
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
        .expect("a fetch failure must not fail the dispatch");
    drop(guard);
    let logs = String::from_utf8(buf.lock().unwrap().clone()).unwrap();

    // WHEN: both open-meteo attempts failed.
    assert_eq!(om_attempts.load(Ordering::SeqCst), 2, "first attempt + one retry");

    // THEN: one WARN whose err field carries the whole chain.
    let warns: Vec<&str> = logs
        .lines()
        .filter(|l| l.contains("WARN") && l.contains("weather: open-meteo fetch failed"))
        .collect();
    assert_eq!(warns.len(), 1, "exactly one fetch-failure WARN; logs:\n{logs}");
    let err_field = warns[0]
        .split_once("err=")
        .map(|(_, rest)| rest)
        .expect("WARN carries an err field");
    // Top-level anyhow context added by the client ...
    assert!(err_field.contains("GET http://127.0.0.1:"), "top-level context missing: {err_field}");
    // ... then reqwest's own error and the cause beneath it.
    assert!(
        err_field.contains("error sending request"),
        "reqwest error missing from chain: {err_field}"
    );
    let reqwest_tail = err_field.split_once("error sending request").unwrap().1;
    assert!(
        reqwest_tail.matches(": ").count() >= 1,
        "underlying reqwest cause missing from chain: {err_field}"
    );

    // AND: the error-template branch fires (spoken, no Gemma call).
    let template = format!("I couldn't reach the weather service for {location} just now.");
    assert_eq!(outcome.result["state"], "fetch_failed");
    assert_eq!(outcome.result["spoken"].as_str(), Some(template.as_str()));
    assert_eq!(*piper_spoken.lock().unwrap(), vec![template]);
    assert_eq!(ollama_calls.load(Ordering::SeqCst), 0, "Gemma must not be called");
}
