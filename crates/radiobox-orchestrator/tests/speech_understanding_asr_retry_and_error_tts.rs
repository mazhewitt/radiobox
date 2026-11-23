//! `/listen` ASR failure handling, driven through the real handler with a
//! gRPC ASR stub, a capturing Piper stub and a counting Ollama stub:
//!
//! - a deadline miss on the first `Transcribe` is rescued by the one retry,
//!   and the turn then routes exactly as an un-retried turn would;
//! - under `RADIOBOX_ASR_FALLBACK=error`, an unreachable ASR (refused, or
//!   stalled on both the first call and the retry) speaks the Piper apology,
//!   records an `error` activation, returns 5xx and never calls the LLM.
//!
//! Each test runs on an explicit current_thread runtime because the span
//! capture hook is thread-local; the handler must run on the capturing thread.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::Router;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// Long enough to blow any `asr_timeout_ms` these tests configure; the
/// client gives up at its deadline, so the test never waits this out.
const STALL: Duration = Duration::from_secs(60);

/// ASR stub whose first `stalled_calls` calls stall past the deadline (the
/// shared host loading another model) and whose later calls answer at once.
struct StallingAsr {
    calls: Arc<AtomicUsize>,
    stalled_calls: usize,
    transcript: &'static str,
}

#[tonic::async_trait]
impl Asr for StallingAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n < self.stalled_calls {
            tokio::time::sleep(STALL).await;
        }
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_stalling_asr(
    stalled_calls: usize,
    transcript: &'static str,
) -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let stub = StallingAsr {
        calls: calls.clone(),
        stalled_calls,
        transcript,
    };
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(stub))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    (format!("http://{addr}"), calls)
}

/// Ollama stub that counts every request on any path and answers 500, so a
/// test can assert the LLM was never invoked.
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let tracked = calls.clone();
    let router = Router::new().fallback(move || {
        let tracked = tracked.clone();
        async move {
            tracked.fetch_add(1, Ordering::SeqCst);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    });
    (spawn_server(router).await, calls)
}

struct Turn {
    status: StatusCode,
    body: Value,
    spans: Vec<Value>,
    activation: Option<Value>,
    piper_texts: Arc<Mutex<Vec<String>>>,
    ollama_calls: Arc<AtomicUsize>,
}

/// Run one `/listen` turn against `asr_url` with `fallback`, a capturing
/// Piper stub, a counting Ollama stub and activation records on.
fn run_turn(
    rt: &tokio::runtime::Runtime,
    asr_url: String,
    asr_timeout_ms: u64,
    fallback: AsrFallback,
) -> Turn {
    let (piper, piper_texts) = rt.block_on(spawn_piper_capturing_text());
    let (ollama, ollama_calls) = rt.block_on(spawn_counting_ollama());
    let tmp = tempfile::TempDir::new().expect("tempdir");

    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let cfg = Config {
        asr_url,
        asr_timeout_ms,
        asr_fallback: fallback,
        activations_enabled: true,
        activations_dir: tmp.path().to_path_buf(),
        timer_state_path: tmp.path().join("timers.json"),
        ..config_with_tts_satellite(&piper.base_url, "http://127.0.0.1:1")
    };
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    let (status, body) = rt.block_on(async {
        let response = app
            .oneshot(multipart_listen_request(
                "su-asr-retry-error",
                "RIFFfakeWAVE-payload",
                None,
                None,
                None,
                None,
            ))
            .await
            .expect("listen response");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.expect("body");
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    });
    let activation = rt.block_on(await_activation_json(tmp.path()));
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
        body,
        spans,
        activation,
        piper_texts,
        ollama_calls,
    }
}

/// Poll for the turn's activation record (written off the response path).
async fn await_activation_json(dir: &std::path::Path) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
            while let Ok(Some(e)) = rd.next_entry().await {
                let name = e.file_name().into_string().unwrap_or_default();
                if name.ends_with(".json") && name != "timers.json" {
                    if let Ok(bytes) = tokio::fs::read(e.path()).await {
                        if let Ok(v) = serde_json::from_slice(&bytes) {
                            return Some(v);
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    None
}

fn asr_span(turn: &Turn) -> &Value {
    turn.spans
        .iter()
        .find(|s| s["stage"] == "voice.asr")
        .unwrap_or_else(|| panic!("voice.asr span missing; got {:?}", turn.spans))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// The Piper apology, the `error`/`asr unavailable` activation, the 5xx and
/// the absence of any LLM call: everything the error fallback promises.
fn assert_error_fallback_turn(turn: &Turn) {
    assert!(turn.status.is_server_error(), "status {}", turn.status);

    let texts = turn.piper_texts.lock().unwrap().clone();
    assert_eq!(texts.len(), 1, "exactly one Piper utterance: {texts:?}");
    let apology = texts[0].to_lowercase();
    assert!(
        apology.contains("sorry") && apology.contains("try again"),
        "Piper apology asking the user to retry: {apology:?}"
    );
    assert!(
        turn.spans.iter().any(|s| s["stage"] == "orch.tts.error"),
        "error TTS span emitted; got {:?}",
        turn.spans
    );

    let record = turn.activation.as_ref().expect("activation record written");
    assert_eq!(record["outcome"], json!("error"), "{record}");
    assert_eq!(record["error"], json!("asr unavailable"), "{record}");

    assert_eq!(
        turn.ollama_calls.load(Ordering::SeqCst),
        0,
        "no LLM call is made for an ASR-unavailable turn"
    );
}

// spec: speech-understanding/asr-server-unreachable-triggers-piper-error-tts-and-5xx
#[test]
fn refused_asr_under_error_fallback_speaks_piper_apology_and_returns_5xx_without_llm() {
    let _guard = env_guard();
    let rt = runtime();
    // Port 1: connection refused.
    let turn = run_turn(&rt, "http://127.0.0.1:1".to_string(), 2000, AsrFallback::Error);
    assert_error_fallback_turn(&turn);
}

// spec: speech-understanding/asr-is-unreachable-under-the-error-fallback
#[test]
fn asr_stalled_through_the_retry_under_error_fallback_speaks_error_and_returns_5xx_without_llm() {
    let _guard = env_guard();
    let rt = runtime();
    let (asr_url, asr_calls) = rt.block_on(spawn_stalling_asr(usize::MAX, "set a timer for five minutes"));
    let turn = run_turn(&rt, asr_url, 300, AsrFallback::Error);

    assert_eq!(asr_calls.load(Ordering::SeqCst), 2, "first call and its one retry");
    assert_eq!(asr_span(&turn)["attrs"]["retried"], json!(true), "{}", asr_span(&turn));
    assert_error_fallback_turn(&turn);
}

// spec: speech-understanding/a-stalled-transcription-is-rescued-by-the-retry
#[test]
fn stalled_first_transcription_is_rescued_by_the_retry_and_routes_as_unretried() {
    let _guard = env_guard();
    let rt = runtime();
    let transcript = "set a timer for five minutes";

    let (control_url, control_calls) = rt.block_on(spawn_stalling_asr(0, transcript));
    let control = run_turn(&rt, control_url, 2000, AsrFallback::Error);
    assert_eq!(control_calls.load(Ordering::SeqCst), 1);

    let (asr_url, asr_calls) = rt.block_on(spawn_stalling_asr(1, transcript));
    let turn = run_turn(&rt, asr_url, 2000, AsrFallback::Error);

    assert_eq!(asr_calls.load(Ordering::SeqCst), 2, "first call stalled, retry answered");
    assert_eq!(turn.status, StatusCode::OK, "no 5xx: {}", turn.body);
    assert_eq!(turn.status, control.status);
    assert_eq!(turn.body["tool"], json!("start_timer"), "{}", turn.body);
    // The fresh timer id is the only per-turn difference.
    let without_timer_id = |body: &Value| {
        let mut body = body.clone();
        body["result"]["timer_id"] = Value::Null;
        body
    };
    assert_eq!(
        without_timer_id(&turn.body),
        without_timer_id(&control.body),
        "routes exactly as the un-retried turn"
    );
    assert!(
        !turn.spans.iter().any(|s| s["stage"] == "orch.tts.error"),
        "no error TTS; spans {:?}",
        turn.spans
    );
    let texts = turn.piper_texts.lock().unwrap().clone();
    assert!(
        texts.iter().all(|t| !t.to_lowercase().contains("couldn't hear you")),
        "no ASR apology spoken: {texts:?}"
    );
    let span = asr_span(&turn);
    assert_eq!(span["attrs"]["retried"], json!(true), "{span}");
    assert!(span["attrs"]["retry_first_attempt_ms"].as_i64().is_some(), "{span}");
    assert_eq!(asr_span(&control)["attrs"].get("retried"), None);
    let record = turn.activation.as_ref().expect("activation record written");
    assert_ne!(record["outcome"], json!("error"), "{record}");
}
