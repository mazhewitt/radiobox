//! `/health`'s `tool_call` block, driven by the REAL tool-call probe
//! (`ranker_probe::probe_tool_call_once`) against a stub Ollama and recorded
//! into the server's cached probe state, exactly as the background loop does.
//!
//! Own test binary because one test installs a log-capturing subscriber.

mod http_common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_probe::{
    probe_tool_call_once, RankerProbeResult, TOOL_PROBE_EXPECTED_TOOL, TOOL_PROBE_UTTERANCE,
};
use radiobox_orchestrator::server::ServerState;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};
use tower::util::ServiceExt;

fn voice_cfg(base_url: &str) -> VoiceConfig {
    VoiceConfig {
        ollama_base_url: base_url.to_string(),
        model: "gemma4:e4b".to_string(),
        keep_alive: "1m".to_string(),
        request_timeout_secs: 10,
    }
}

/// Ollama `/api/chat` stub answering with one tool call named `name`.
async fn spawn_tool_call_ollama(name: &'static str) -> TestServer {
    let app = Router::new().route(
        "/api/chat",
        post(move || async move {
            Json(json!({
                "message": {
                    "role": "assistant",
                    "tool_calls": [{
                        "function": {
                            "name": name,
                            "arguments": {"item": "spaghetti", "heard_text": TOOL_PROBE_UTTERANCE}
                        }
                    }]
                },
                "done": true
            }))
        }),
    );
    spawn_server(app).await
}

async fn get_health(state: &Arc<ServerState>) -> (StatusCode, Value) {
    let response = router(state.clone())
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

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

// spec: content-resolution/a-healthy-tool-call-probe-reports-ok
#[tokio::test]
async fn healthy_tool_call_probe_reports_ok_on_health_and_logs_info() {
    let ollama = spawn_tool_call_ollama(TOOL_PROBE_EXPECTED_TOOL).await;
    let state = ServerState::new(test_config()).expect("server state");

    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let result = probe_tool_call_once(&voice_cfg(&ollama.base_url)).await;
    drop(guard);

    state.tool_call_probe.record(result).await;
    let (status, json) = get_health(&state).await;
    assert_eq!(status, StatusCode::OK);
    let tool_call = &json["tool_call"];
    assert_eq!(tool_call["status"], Value::String("ok".into()), "{tool_call}");
    assert!(
        tool_call["last_probe_at"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "ok probe must carry a last_probe_at timestamp: {tool_call}"
    );
    assert!(tool_call.get("reason").is_none(), "ok carries no reason: {tool_call}");

    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    let line = text
        .lines()
        .find(|l| l.contains("tool-call liveness probe ok"))
        .unwrap_or_else(|| panic!("no INFO 'tool-call liveness probe ok' line in: {text}"));
    assert!(line.contains("INFO"), "line must be INFO level: {line}");
}

// spec: content-resolution/an-unreachable-model-is-distinguishable-from-a-wrong-answer
#[tokio::test]
async fn unreachable_model_reads_degraded_with_a_transport_reason_distinct_from_answered_wrong() {
    // Port 1 is privileged and always refused.
    let unreachable = probe_tool_call_once(&voice_cfg("http://127.0.0.1:1")).await;
    let state = ServerState::new(test_config()).expect("server state");
    state.tool_call_probe.record(unreachable).await;
    let (status, json) = get_health(&state).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool_call"]["status"], Value::String("degraded".into()));
    let unreachable_reason = json["tool_call"]["reason"]
        .as_str()
        .expect("degraded carries a reason")
        .to_string();
    assert!(
        unreachable_reason.contains("unreachable"),
        "reason must name the transport failure: {unreachable_reason}"
    );
    assert!(
        !unreachable_reason.contains("answered wrong"),
        "transport failure must not read as answered-wrong: {unreachable_reason}"
    );

    // The answered-wrong case through the same surface reads differently.
    let ollama = spawn_tool_call_ollama("play_live_radio").await;
    let wrong = probe_tool_call_once(&voice_cfg(&ollama.base_url)).await;
    state.tool_call_probe.record(wrong).await;
    let (_, json) = get_health(&state).await;
    assert_eq!(json["tool_call"]["status"], Value::String("degraded".into()));
    let wrong_reason = json["tool_call"]["reason"].as_str().expect("reason");
    assert!(wrong_reason.contains("answered wrong"), "{wrong_reason}");
    assert!(!wrong_reason.contains("unreachable"), "{wrong_reason}");
    assert_ne!(unreachable_reason, wrong_reason);
}

// spec: content-resolution/a-degraded-tool-call-probe-is-informational-only
#[tokio::test]
async fn degraded_tool_call_probe_keeps_health_200_and_leaves_the_ranker_block_unchanged() {
    let state = ServerState::new(test_config()).expect("server state");
    state
        .ranker_probe
        .record(RankerProbeResult {
            ok: true,
            reason: None,
            checked_at: "2026-11-23T10:00:00Z".to_string(),
        })
        .await;
    let (_, before) = get_health(&state).await;

    let degraded = probe_tool_call_once(&voice_cfg("http://127.0.0.1:1")).await;
    state.tool_call_probe.record(degraded).await;
    let (status, after) = get_health(&state).await;

    assert_eq!(status, StatusCode::OK, "a degraded tool_call block must not fail /health");
    assert_eq!(after["tool_call"]["status"], Value::String("degraded".into()));
    assert_eq!(after["ranker"], before["ranker"], "ranker block must be unchanged");
    assert_eq!(after["ranker"]["status"], Value::String("ok".into()));
    assert_eq!(
        after["ranker"]["last_probe_at"],
        Value::String("2026-11-23T10:00:00Z".into())
    );
    assert!(after["ranker"].get("reason").is_none());
}
