//! Content-resolution liveness probes, end to end: the REAL background probe
//! loop (`run_ranker_probe`) runs against a stubbed Ollama, writes into the
//! `ServerState` probe caches, and `GET /health` is read afterwards. Proves
//! that an answered-wrong model reads differently from an unreachable one, on
//! the `/health` blocks operators and alerts actually look at.

mod http_common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_probe::run_ranker_probe;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

#[derive(Clone)]
struct CaptureWriter(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
    type Writer = CaptureWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn log_capture() -> Arc<std::sync::Mutex<Vec<u8>>> {
    static CAPTURE: std::sync::OnceLock<Arc<std::sync::Mutex<Vec<u8>>>> =
        std::sync::OnceLock::new();
    CAPTURE
        .get_or_init(|| {
            let buf = Arc::new(std::sync::Mutex::new(Vec::new()));
            let subscriber = tracing_subscriber::fmt()
                .with_writer(CaptureWriter(buf.clone()))
                .with_ansi(false)
                .with_max_level(tracing::Level::INFO)
                .finish();
            let _ = tracing::subscriber::set_global_default(subscriber);
            buf
        })
        .clone()
}

fn captured_lines_with(needles: &[&str]) -> Vec<String> {
    let buf = log_capture();
    let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
    String::from_utf8_lossy(&guard)
        .lines()
        .filter(|l| needles.iter().all(|n| l.contains(n)))
        .map(str::to_string)
        .collect()
}

fn probe_cfg(base_url: &str) -> radiobox_voice::VoiceConfig {
    radiobox_voice::VoiceConfig {
        ollama_base_url: base_url.to_string(),
        model: "gemma4:e4b".to_string(),
        keep_alive: "1m".to_string(),
        request_timeout_secs: 10,
    }
}

async fn spawn_chat_stub(body: Value) -> TestServer {
    let app = Router::new().route(
        "/api/chat",
        post(move || {
            let b = body.clone();
            async move { Json(b) }
        }),
    );
    spawn_server(app).await
}

async fn get_health(app: Router) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&body).expect("json"))
}

/// Run ONE tick of the real background loop against `base_url`, wait (bounded
/// poll, no fixed sleep) until both probe caches are written, then read
/// `/health`.
async fn health_after_one_probe_tick(base_url: &str) -> Value {
    let state = ServerState::new(test_config()).expect("server state");
    let handle = tokio::spawn(run_ranker_probe(
        probe_cfg(base_url),
        state.ranker_probe.clone(),
        state.tool_call_probe.clone(),
        Duration::from_millis(1),
        Duration::from_secs(3600),
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if state.ranker_probe.snapshot().await.is_some()
            && state.tool_call_probe.snapshot().await.is_some()
        {
            break;
        }
        assert!(Instant::now() < deadline, "probe loop never recorded a result");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    handle.abort();
    let (status, json) = get_health(router(state)).await;
    assert_eq!(status, StatusCode::OK, "a degraded probe never flips /health");
    json
}

fn ranker_reply(content: &str) -> Value {
    json!({"message": {"role": "assistant", "content": content}, "done": true})
}

fn tool_reply(name: &str) -> Value {
    json!({
        "message": {
            "role": "assistant",
            "content": "",
            "tool_calls": [{"function": {"name": name, "arguments": {"item": "spaghetti"}}}]
        },
        "done": true
    })
}

// spec: content-resolution/a-responding-but-broken-ranker-is-distinguished-from-an-unreachable-one
#[tokio::test]
async fn health_reports_answered_wrong_ranker_distinctly_from_an_unreachable_one() {
    let unreachable = health_after_one_probe_tick("http://127.0.0.1:1").await;
    assert_eq!(unreachable["ranker"]["status"], Value::String("degraded".into()));
    let unreachable_reason = unreachable["ranker"]["reason"]
        .as_str()
        .expect("degraded ranker carries a reason")
        .to_string();
    assert!(
        unreachable_reason.contains("unreachable"),
        "transport failure names itself: {unreachable_reason}"
    );

    let cases = [
        ("malformed", "not json at all", "malformed"),
        ("out-of-range", "{\"index\": 99, \"reason\": \"oops\"}", "out-of-range"),
        ("no match", "{\"index\": null, \"reason\": \"none\"}", "no match"),
    ];
    for (case, content, expected) in cases {
        let stub = spawn_chat_stub(ranker_reply(content)).await;
        let json = health_after_one_probe_tick(&stub.base_url).await;
        assert_eq!(
            json["ranker"]["status"],
            Value::String("degraded".into()),
            "{case}: ranker block must report degraded: {json}"
        );
        let reason = json["ranker"]["reason"]
            .as_str()
            .unwrap_or_else(|| panic!("{case}: degraded ranker carries a reason"));
        assert!(
            reason.contains(expected),
            "{case}: reason must name the answered-wrong kind; got: {reason}"
        );
        assert!(
            !reason.contains("unreachable"),
            "{case}: an answering ranker must not read as a transport failure; got: {reason}"
        );
        assert_ne!(reason, unreachable_reason);
    }
}

// spec: content-resolution/a-model-that-answers-but-emits-no-tool-call-is-degraded-as-answered-wrong
#[tokio::test]
async fn health_and_warn_log_report_a_tool_call_probe_that_answers_without_the_tool() {
    let _ = log_capture();

    // Prose, no tool call.
    let prose = spawn_chat_stub(ranker_reply("Sure, I have added that for you.")).await;
    let json = health_after_one_probe_tick(&prose.base_url).await;
    assert_eq!(json["tool_call"]["status"], Value::String("degraded".into()));
    let reason = json["tool_call"]["reason"]
        .as_str()
        .expect("degraded tool_call carries a reason");
    assert!(
        reason.contains("answered wrong") && reason.contains("no tool call"),
        "prose reply reads as answered wrong and names what came back; got: {reason}"
    );
    assert!(
        !captured_lines_with(&["tool-call liveness probe DEGRADED", "no tool call"]).is_empty(),
        "a WARN line with `tool-call liveness probe DEGRADED` must be emitted"
    );

    // A tool call with the wrong name.
    let wrong = spawn_chat_stub(tool_reply("zz_unexpected_probe_tool")).await;
    let json = health_after_one_probe_tick(&wrong.base_url).await;
    assert_eq!(json["tool_call"]["status"], Value::String("degraded".into()));
    let reason = json["tool_call"]["reason"]
        .as_str()
        .expect("degraded tool_call carries a reason");
    assert!(
        reason.contains("answered wrong") && reason.contains("zz_unexpected_probe_tool"),
        "wrong tool reads as answered wrong and names the tool; got: {reason}"
    );
    let warns = captured_lines_with(&["tool-call liveness probe DEGRADED", "zz_unexpected_probe_tool"]);
    assert!(
        warns.iter().any(|l| l.contains("WARN")),
        "a WARN line with `tool-call liveness probe DEGRADED` must be emitted; got: {warns:?}"
    );
}
