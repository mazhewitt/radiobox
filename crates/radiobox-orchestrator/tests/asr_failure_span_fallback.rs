//! `voice.asr` span on a FAILED transcription: `ok=false`, a bounded
//! `attrs.error_kind` (a deadline miss is `"timeout"` whether the client or the
//! server enforced it), the full `attrs.error` string, and the turn continues
//! per `RADIOBOX_ASR_FALLBACK` (`gemma_text` → aggregator `voice.intent` span;
//! `error` → 5xx with no further `voice.*` spans).
//!
//! Uses an explicit current_thread runtime because the span capture hook is
//! thread-local; the handler must run on the capturing thread.
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::net::TcpListener;
use tonic::{transport::Server, Code, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const BOUNDED_KINDS: [&str; 4] = ["timeout", "unavailable", "server_error", "invalid_response"];

/// ASR stub that fails every call with one fixed status, counting calls.
struct FailingAsr {
    code: Code,
    message: &'static str,
    calls: Arc<AtomicUsize>,
}

#[tonic::async_trait]
impl Asr for FailingAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(Status::new(self.code, self.message))
    }
}

async fn spawn_failing_asr(code: Code, message: &'static str) -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let svc = FailingAsr {
        code,
        message,
        calls: calls.clone(),
    };
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(svc))
            .serve_with_incoming(incoming)
            .await
            .expect("serve");
    });
    (format!("http://{addr}"), calls)
}

fn listen_request() -> axum::http::Request<axum::body::Body> {
    let boundary = "asr-fail-boundary";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n--{boundary}--\r\n"
    );
    axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body))
        .expect("listen request")
}

struct Turn {
    status: axum::http::StatusCode,
    spans: Vec<Value>,
}

/// Drive one `/listen` turn against `asr_url` with `fallback`, capturing spans.
fn run_turn(rt: &tokio::runtime::Runtime, asr_url: String, fallback: AsrFallback, tag: &str) -> Turn {
    // Every test in this binary sets the same value, so parallel tests agree.
    // Port 1 refuses at once: the aggregator LLM call fails fast offline.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
    let cfg = Config {
        asr_url,
        asr_timeout_ms: 2000,
        asr_fallback: fallback,
        timer_state_path: std::env::temp_dir()
            .join(format!("radiobox-test-asr-fail-{tag}-timer.json")),
        ..Config::test_default()
    };
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    let response = rt.block_on(async { app.oneshot(listen_request()).await.expect("response") });
    let spans = test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    Turn {
        status: response.status(),
        spans,
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn asr_span(spans: &[Value]) -> (usize, &Value) {
    spans
        .iter()
        .enumerate()
        .find(|(_, s)| s["stage"] == "voice.asr")
        .unwrap_or_else(|| panic!("voice.asr span missing; got {spans:?}"))
}

/// Assert the failed-ASR span shape and return it.
fn assert_failed_asr_span<'a>(spans: &'a [Value], kind: &str, message: &str) -> &'a Value {
    let (_, asr) = asr_span(spans);
    assert_eq!(asr["ok"], Value::Bool(false), "voice.asr must be ok=false: {asr}");
    let got = asr["attrs"]["error_kind"].as_str().unwrap_or_default();
    assert!(BOUNDED_KINDS.contains(&got), "error_kind not bounded: {asr}");
    assert_eq!(got, kind, "error_kind; span = {asr}");
    let error = asr["attrs"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains(message) && error.len() > got.len(),
        "attrs.error must carry the full error string; span = {asr}"
    );
    asr
}

/// The client-side face of a deadline miss (gRPC DEADLINE_EXCEEDED) and its
/// retry both fail → `"timeout"`; `gemma_text` fallback reaches the aggregator
/// and emits `voice.intent`.
// spec: latency-observability/asr-failure-marked-but-does-not-stop-the-turn
#[test]
fn asr_deadline_exceeded_after_failed_retry_is_timeout_and_gemma_text_reaches_intent() {
    let rt = rt();
    let (url, calls) = rt.block_on(spawn_failing_asr(Code::DeadlineExceeded, "deadline-from-client"));
    let turn = run_turn(&rt, url, AsrFallback::GemmaText, "deadline");

    let asr = assert_failed_asr_span(&turn.spans, "timeout", "");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "deadline miss is retried once");
    assert_eq!(asr["attrs"]["retried"], Value::Bool(true), "span = {asr}");

    let (asr_idx, _) = asr_span(&turn.spans);
    let intent = turn.spans[asr_idx + 1..]
        .iter()
        .find(|s| s["stage"] == "voice.intent")
        .unwrap_or_else(|| panic!("gemma_text fallback must emit voice.intent; got {:?}", turn.spans));
    assert_eq!(intent["attrs"]["scope"], "aggregator", "intent = {intent}");
}

/// The server-side face of the same deadline miss (CANCELLED) also reports
/// `"timeout"`, not `"server_error"`, after its retry fails too.
// spec: latency-observability/asr-failure-marked-but-does-not-stop-the-turn
#[test]
fn asr_server_cancelled_deadline_miss_is_timeout_not_server_error() {
    let rt = rt();
    let (url, calls) = rt.block_on(spawn_failing_asr(Code::Cancelled, "deadline-from-server"));
    let turn = run_turn(&rt, url, AsrFallback::GemmaText, "cancelled");

    let asr = assert_failed_asr_span(&turn.spans, "timeout", "deadline-from-server");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "deadline miss is retried once");
    assert_eq!(asr["attrs"]["retried"], Value::Bool(true), "span = {asr}");
}

/// A genuine server-side error is `"server_error"`; under the production
/// `error` fallback the turn returns 5xx and emits no further `voice.*` span.
// spec: latency-observability/asr-failure-marked-but-does-not-stop-the-turn
#[test]
fn asr_server_error_is_server_error_and_error_fallback_returns_5xx_without_more_voice_spans() {
    let rt = rt();
    let (url, calls) = rt.block_on(spawn_failing_asr(Code::Internal, "whisper exploded"));
    let turn = run_turn(&rt, url, AsrFallback::Error, "internal");

    assert_failed_asr_span(&turn.spans, "server_error", "whisper exploded");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "non-deadline errors are not retried");
    assert!(turn.status.is_server_error(), "expected 5xx, got {}", turn.status);

    let (asr_idx, _) = asr_span(&turn.spans);
    let later: Vec<&Value> = turn.spans[asr_idx + 1..]
        .iter()
        .filter(|s| s["stage"].as_str().unwrap_or_default().starts_with("voice."))
        .collect();
    assert!(later.is_empty(), "no voice.* spans after a failed ASR under error fallback: {later:?}");
}

/// Connection refused is `"unavailable"`.
// spec: latency-observability/asr-failure-marked-but-does-not-stop-the-turn
#[test]
fn asr_connection_refused_is_unavailable() {
    let rt = rt();
    let turn = run_turn(&rt, "http://127.0.0.1:1".to_string(), AsrFallback::Error, "refused");

    assert_failed_asr_span(&turn.spans, "unavailable", "127.0.0.1:1");
    assert!(turn.status.is_server_error(), "expected 5xx, got {}", turn.status);
}
