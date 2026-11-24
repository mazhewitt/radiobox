//! Canned-WAV short-circuit for confirmation phrases and timer acks, and the
//! Piper fallback when the satellite answers `/play-canned/<id>` with 404:
//! live-radio and stop confirmations skip Piper, timer set/cancel acks go to
//! the satellite (even with Piper down), and a canned 404 logs
//! `tts.canned_fallback`, cancels the deferred ack and speaks via Piper.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::confirmation::dispatch_confirmation;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const PIPER_VOICE: &str = "en_GB-northern_english_male-medium";

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(buf);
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

fn capture_logs(level: tracing::Level) -> (Capture, tracing::subscriber::DefaultGuard) {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .with_max_level(level)
        .finish();
    (capture.clone(), tracing::subscriber::set_default(subscriber))
}

fn tts_satellite_state(tts_url: &str, satellite_url: &str) -> Arc<ServerState> {
    ServerState::new(config_with_tts_satellite(tts_url, satellite_url)).expect("server state")
}

// spec: spoken-response/live-radio-confirmation-skips-piper-when-canned-wav-exists
#[tokio::test]
async fn live_radio_confirmation_plays_canned_wav_and_skips_piper() {
    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = tts_satellite_state(&piper.base_url, &sat.base_url);

    let diag = dispatch_confirmation(&state, "Playing BBC Radio 4")
        .await
        .expect("canned diagnostic");

    assert_eq!(sat_calls.lock().unwrap().play_canned, vec!["playing_radio_4".to_string()]);
    assert_eq!(*piper_count.lock().unwrap(), 0, "Piper /speak must not be called");
    assert!(diag.attempted && diag.success, "canned dispatch must succeed: {diag:?}");
    assert_eq!(diag.voice.as_deref(), Some("canned"));
    // RPC time to a local stub, not WAV playback time nor Piper's 1234 ms.
    let ms = diag.duration_ms.expect("duration_ms set");
    assert!(ms < 1000, "duration_ms must reflect the satellite RPC: {ms}");
}

// spec: spoken-response/stop-confirmation-skips-piper-when-canned-wav-exists
#[tokio::test]
async fn stop_confirmation_plays_stopped_wav_and_skips_piper() {
    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = tts_satellite_state(&piper.base_url, &sat.base_url);

    let diag = dispatch_confirmation(&state, "Stopped").await.expect("canned diagnostic");

    assert_eq!(sat_calls.lock().unwrap().play_canned, vec!["stopped".to_string()]);
    assert_eq!(*piper_count.lock().unwrap(), 0, "Piper /speak must not be called");
    assert_eq!(diag.voice.as_deref(), Some("canned"));
}

#[derive(Default)]
struct FallbackCalls {
    play_canned: Vec<String>,
    cancel_ack: usize,
    piper_texts: Vec<String>,
    cancel_seen_by_piper: Vec<bool>,
}

/// Satellite whose `/play-canned/<id>` answers 404 `unknown_canned_id`
/// (baked WAV missing) and whose `/cancel-ack` answers 202; Piper stub that
/// records the text and whether `/cancel-ack` had already reached the
/// satellite (waited for against a bounded deadline).
async fn spawn_404_satellite_and_piper() -> (TestServer, TestServer, Arc<Mutex<FallbackCalls>>) {
    let calls: Arc<Mutex<FallbackCalls>> = Arc::default();
    let canned = calls.clone();
    let cancel = calls.clone();
    let sat = spawn_server(
        Router::new()
            .route(
                "/play-canned/:id",
                post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let calls = canned.clone();
                    async move {
                        calls.lock().unwrap().play_canned.push(id.clone());
                        (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "error": "unknown_canned_id", "id": id })),
                        )
                    }
                }),
            )
            .route(
                "/cancel-ack",
                post(move || {
                    let calls = cancel.clone();
                    async move {
                        calls.lock().unwrap().cancel_ack += 1;
                        StatusCode::ACCEPTED
                    }
                }),
            ),
    )
    .await;
    let speak = calls.clone();
    let piper = spawn_server(Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let calls = speak.clone();
            async move {
                let deadline = Instant::now() + Duration::from_secs(5);
                let seen = loop {
                    if calls.lock().unwrap().cancel_ack > 0 {
                        break true;
                    }
                    if Instant::now() >= deadline {
                        break false;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                };
                let mut guard = calls.lock().unwrap();
                guard.piper_texts.push(body["text"].as_str().unwrap_or_default().to_string());
                guard.cancel_seen_by_piper.push(seen);
                Json(json!({
                    "success": true,
                    "duration_ms": 1234,
                    "audio_out": "default",
                    "voice": PIPER_VOICE,
                    "chars": 19,
                }))
            }
        }),
    ))
    .await;
    (sat, piper, calls)
}

fn canned_fallback_line(logs: &str) -> Option<String> {
    // Match the whole quoted field value, so a renamed event does not match.
    logs.lines().find(|l| l.contains("event=\"tts.canned_fallback\"")).map(str::to_string)
}

// spec: spoken-response/satellite-returns-404-and-orchestrator-falls-back-to-piper
#[tokio::test]
async fn canned_404_falls_back_to_piper_and_logs_canned_fallback() {
    let (capture, _guard) = capture_logs(tracing::Level::WARN);
    let (sat, piper, calls) = spawn_404_satellite_and_piper().await;
    let state = tts_satellite_state(&piper.base_url, &sat.base_url);

    let diag = dispatch_confirmation(&state, "Playing BBC Radio 4")
        .await
        .expect("Piper diagnostic");

    let snap = calls.lock().unwrap();
    assert_eq!(snap.play_canned, vec!["playing_radio_4".to_string()]);
    assert_eq!(snap.piper_texts, vec!["Playing BBC Radio 4".to_string()]);
    assert!(diag.attempted && diag.success, "diagnostic from Piper: {diag:?}");
    assert_eq!(diag.voice.as_deref(), Some(PIPER_VOICE));
    assert_eq!(diag.duration_ms, Some(1234), "diagnostic must be Piper's");

    let line = canned_fallback_line(&capture.text()).expect("tts.canned_fallback logged");
    assert!(line.contains("WARN"), "canned_fallback must be a warning: {line}");
    assert!(line.contains(" id=\"playing_radio_4\""), "id must be playing_radio_4: {line}");
    assert!(
        line.contains(" reason=\"unknown_canned_id\""),
        "reason must be unknown_canned_id: {line}"
    );
}

// spec: spoken-response/piper-fallback-after-canned-404-issues-cancel-ack
#[tokio::test]
async fn canned_404_issues_cancel_ack_before_piper_speaks_original_text() {
    let (capture, _guard) = capture_logs(tracing::Level::WARN);
    let (sat, piper, calls) = spawn_404_satellite_and_piper().await;
    let state = tts_satellite_state(&piper.base_url, &sat.base_url);

    dispatch_confirmation(&state, "Playing BBC Radio 4").await.expect("Piper diagnostic");

    let snap = calls.lock().unwrap();
    assert!(canned_fallback_line(&capture.text()).is_some(), "tts.canned_fallback logged");
    assert_eq!(snap.cancel_ack, 1, "exactly one POST /cancel-ack");
    assert_eq!(snap.cancel_seen_by_piper, vec![true], "cancel-ack must precede Piper");
    assert_eq!(snap.piper_texts, vec!["Playing BBC Radio 4".to_string()]);
}

// spec: spoken-response/timer-set-ack-carries-a-canned-wav-filename-in-the-response
#[tokio::test]
async fn timer_set_ack_dispatches_canned_wav_baked_into_satellite_image() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = tts_satellite_state(&piper.base_url, &sat.base_url);

    let (status, json) = post_say_text(router(state), "set a 10 minute timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    assert_eq!(sat_calls.lock().unwrap().play_canned, vec!["timer-set-10-minutes".to_string()]);
    assert!(json["result"].get("canned_ack").is_none(), "no canned_ack envelope field");
    assert_eq!(*piper_count.lock().unwrap(), 0, "Piper must not be invoked");

    // The WAV ships at /opt/radiobox/canned/ in the satellite image: the
    // Containerfile copies sounds/canned/ there, and the WAV is in that tree.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(root.join("sounds/canned/timer-set-10-minutes.wav").is_file());
    let containerfile = std::fs::read_to_string(root.join("satellite/Containerfile")).unwrap();
    assert!(
        containerfile.lines().any(|l| l.trim() == "COPY sounds/canned/ /opt/radiobox/canned/"),
        "satellite image must bake sounds/canned/ into /opt/radiobox/canned/"
    );
}

// spec: spoken-response/cancel-ack-with-piper-container-down
#[tokio::test]
async fn cancel_timer_ack_plays_canned_wav_with_piper_unreachable() {
    let _env = env_guard();
    let (capture, _guard) = capture_logs(tracing::Level::TRACE);
    let ollama =
        spawn_ollama_returning_tool("cancel_timer", json!({ "heard_text": "cancel the timer" }))
            .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (sat, sat_calls) = spawn_canned_satellite().await;
    // Nothing listens on port 1: Piper is down.
    let state = tts_satellite_state("http://127.0.0.1:1", &sat.base_url);
    state.timer_service.set(Duration::from_secs(60), None);

    let (status, json) = post_say_text(router(state.clone()), "cancel the timer").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"], Value::String("cancel_timer".into()));
    assert_eq!(sat_calls.lock().unwrap().play_canned, vec!["timer-cancelled".to_string()]);
    assert_eq!(json["result"]["had_timer"], Value::Bool(true));
    assert!(state.timer_service.snapshot().is_empty(), "timer must be cancelled");
    assert_eq!(json["result"]["tts"]["voice"], Value::String("canned".into()));
    assert!(json["result"]["tts"]["error"].is_null(), "no TTS error: {}", json["result"]["tts"]);
    let logs = capture.text();
    let piper_errors: Vec<&str> = logs
        .lines()
        .filter(|l| l.contains("WARN") || l.contains("ERROR"))
        .filter(|l| {
            let l = l.to_lowercase();
            l.contains("piper") || l.contains("tts") || l.contains("speak")
        })
        .collect();
    assert!(piper_errors.is_empty(), "no Piper-related error expected: {piper_errors:?}");
}
