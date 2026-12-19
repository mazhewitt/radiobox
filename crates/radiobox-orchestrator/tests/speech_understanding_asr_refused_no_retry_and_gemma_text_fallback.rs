//! `/listen` ASR failure handling that the retry / error-TTS tests leave open:
//!
//! - a connection refusal is retried exactly once after a short backoff; the
//!   second failure is what `RADIOBOX_ASR_FALLBACK` then acts on;
//! - under `RADIOBOX_ASR_FALLBACK=gemma_text` the LLM is called with the
//!   placeholder text `"audio transcription unavailable"` and no audio, and
//!   the failed `voice.asr` span records the ASR failure.
//!
//! Each test runs on an explicit current_thread runtime because the span
//! capture hook is thread-local; the handler must run on the capturing thread.

mod http_common;

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::Router;
use http_common::*;
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tower::util::ServiceExt;

/// Port 1 on loopback: nothing listens, so the connect is refused at once.
const REFUSED_ASR_URL: &str = "http://127.0.0.1:1";

const PLACEHOLDER: &str = "audio transcription unavailable";

/// Ollama stub that records every request body and answers 500.
async fn spawn_recording_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let tracked = bodies.clone();
    let router = Router::new().fallback(move |body: Bytes| {
        let tracked = tracked.clone();
        async move {
            let parsed = serde_json::from_slice(&body).unwrap_or(Value::Null);
            tracked.lock().unwrap().push(parsed);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    });
    (spawn_server(router).await, bodies)
}

struct Turn {
    status: StatusCode,
    spans: Vec<Value>,
    piper_texts: Arc<Mutex<Vec<String>>>,
    ollama_bodies: Arc<Mutex<Vec<Value>>>,
}

/// Run one `/listen` turn against a refused ASR with `fallback`.
fn run_refused_turn(rt: &tokio::runtime::Runtime, fallback: AsrFallback) -> Turn {
    let (piper, piper_texts) = rt.block_on(spawn_piper_capturing_text());
    let (ollama, ollama_bodies) = rt.block_on(spawn_recording_ollama());
    let tmp = tempfile::TempDir::new().expect("tempdir");

    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let cfg = Config {
        asr_url: REFUSED_ASR_URL.to_string(),
        asr_timeout_ms: 2000,
        asr_fallback: fallback,
        timer_state_path: tmp.path().join("timers.json"),
        ..config_with_tts_satellite(&piper.base_url, "http://127.0.0.1:1")
    };
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    let status = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            "su-asr-refused",
            "RIFFfakeWAVE-payload",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response")
        .status()
    });
    let spans: Vec<Value> = test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();

    match previous {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
    drop(tmp);
    Turn {
        status,
        spans,
        piper_texts,
        ollama_bodies,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// The turn's one `voice.asr` span, after a single retry: the span is marked
/// `retried` and still reports the connection failure, so the fallback sees
/// the failure of the second attempt.
fn single_asr_span_retried_once(turn: &Turn) -> &Value {
    let asr: Vec<&Value> = turn.spans.iter().filter(|s| s["stage"] == "voice.asr").collect();
    assert_eq!(asr.len(), 1, "one voice.asr span; got {:?}", turn.spans);
    let span = asr[0];
    assert_eq!(span["ok"], json!(false), "{span}");
    assert_eq!(span["attrs"]["error_kind"], json!("unavailable"), "{span}");
    assert_eq!(span["attrs"]["retried"], json!(true), "one retry after the refusal: {span}");
    assert!(span["attrs"].get("retry_first_attempt_ms").is_some(), "{span}");
    span
}

// spec: speech-understanding/a-transient-connection-failure-is-rescued-by-the-retry
#[test]
fn refused_asr_is_retried_once_and_the_error_fallback_applies_after_the_second_attempt() {
    let _guard = env_guard();
    let rt = runtime();
    let turn = run_refused_turn(&rt, AsrFallback::Error);

    single_asr_span_retried_once(&turn);
    assert!(turn.status.is_server_error(), "error fallback is 5xx, got {}", turn.status);
    assert!(
        turn.spans.iter().any(|s| s["stage"] == "orch.tts.error"),
        "error fallback speaks the error TTS; got {:?}",
        turn.spans
    );
    assert_eq!(turn.piper_texts.lock().unwrap().len(), 1, "one apology");
    assert!(turn.ollama_bodies.lock().unwrap().is_empty(), "no LLM call");
}

// spec: speech-understanding/asr-is-unreachable-under-the-gemma-text-fallback
#[test]
fn refused_asr_under_gemma_text_calls_the_llm_with_placeholder_text_and_no_audio() {
    let _guard = env_guard();
    let rt = runtime();
    let turn = run_refused_turn(&rt, AsrFallback::GemmaText);

    // The failure is recorded for diagnosis on the voice.asr span.
    let span = single_asr_span_retried_once(&turn);
    let error = span["attrs"]["error"].as_str().unwrap_or_default();
    assert!(error.contains("127.0.0.1:1"), "full ASR error recorded: {span}");

    let bodies = turn.ollama_bodies.lock().unwrap().clone();
    assert!(!bodies.is_empty(), "gemma_text invokes the LLM");
    let mut saw_placeholder = false;
    for body in &bodies {
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        for m in &messages {
            assert!(m.get("images").is_none(), "no audio sent to the LLM: {m}");
            let content = m["content"].as_str().unwrap_or_default();
            assert!(!content.contains("RIFF"), "no WAV bytes in the prompt: {m}");
            if m["role"] == "user" && content.contains(PLACEHOLDER) {
                saw_placeholder = true;
            }
        }
    }
    assert!(saw_placeholder, "LLM user turn carries {PLACEHOLDER:?}; bodies {bodies:?}");
}
