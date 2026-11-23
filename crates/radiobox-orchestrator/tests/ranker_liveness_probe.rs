//! `/health`'s ranker-liveness block.
//!
//! Two of these tests pin design decisions rather than behaviour, and both
//! exist because `/health` drives Quadlet `HealthOnFailure=kill`:
//!
//! * `health_poll_never_invokes_the_ranker` pins "the probe runs on its own
//!   schedule, `/health` reads a cached result" — inlining the LLM call into
//!   the handler puts a multi-second call on a 10-second liveness budget.
//! * `degraded_ranker_does_not_flip_health_status` pins "a degraded ranker is
//!   informational only" — letting it fail the response turns an Ollama
//!   outage into an orchestrator restart storm.

mod http_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_probe::RankerProbeResult;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

/// An Ollama stub that counts `/api/chat` calls (the ranker's endpoint) and
/// separately serves `/api/tags` (the existing dependency reachability probe,
/// which /health legitimately calls on every poll).
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let counter = chat_calls.clone();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let counter = counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "message": {"role": "assistant", "content": "{\"index\": 1}"},
                        "done": true
                    }))
                }
            }),
        );
    (spawn_server(app).await, chat_calls)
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

// spec: content-resolution/the-probe-does-not-fire-on-a-health-poll
#[tokio::test]
async fn health_poll_never_invokes_the_ranker() {
    let (ollama, chat_calls) = spawn_counting_ollama().await;

    // `ServerState::new` is synchronous and reads OLLAMA_BASE_URL via
    // `VoiceConfig::default()`, so the process-wide env mutation is confined
    // to this non-async block — the guard is never held across an await.
    let state = {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
        let state = ServerState::new(test_config()).expect("server state");
        match previous {
            Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
        state
    };

    for _ in 0..5 {
        let (status, json) = get_health(router(state.clone())).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            json.get("ranker").is_some(),
            "/health must carry a ranker block"
        );
    }

    assert_eq!(
        chat_calls.load(Ordering::SeqCst),
        0,
        "/health must read a CACHED probe result — never call the ranker \
         inline. /health drives Quadlet HealthOnFailure=kill on a 10s budget; \
         a multi-second LLM call there can false-kill a live orchestrator."
    );
}

// spec: content-resolution/an-unreachable-ranker-reports-degraded-not-silence
// spec: content-resolution/the-probe-does-not-fire-on-a-health-poll
#[tokio::test]
async fn degraded_ranker_does_not_flip_health_status() {
    let state = ServerState::new(test_config()).expect("server state");
    state
        .ranker_probe
        .record(RankerProbeResult {
            ok: false,
            reason: Some("ranker unreachable: POST /api/chat".to_string()),
            checked_at: "2026-07-27T09:00:00Z".to_string(),
        })
        .await;

    let (status, json) = get_health(router(state)).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "a degraded ranker is NOT an orchestrator liveness failure — the \
         orchestrator degrades to the deterministic fallback and keeps \
         working. Failing /health here turns an Ollama outage into a \
         container restart storm."
    );
    assert_eq!(json["ranker"]["status"], Value::String("degraded".into()));
    assert_eq!(
        json["ranker"]["reason"],
        Value::String("ranker unreachable: POST /api/chat".into())
    );
    assert_eq!(
        json["ranker"]["last_probe_at"],
        Value::String("2026-07-27T09:00:00Z".into())
    );
    // The rest of the response is untouched — the block is additive.
    assert_eq!(json["orchestrator"]["running"], Value::Bool(true));
}

// spec: content-resolution/a-working-ranker-reports-healthy
// spec: content-resolution/a-probe-that-has-never-run-is-not-reported-as-healthy
#[tokio::test]
async fn never_run_probe_is_distinguishable_from_a_passed_one() {
    // Never run: status "unknown", null timestamp. "The probe says ok" is
    // meaningless if you can't tell it last ran three days ago — or never.
    let state = ServerState::new(test_config()).expect("server state");
    let (status, json) = get_health(router(state)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ranker"]["status"], Value::String("unknown".into()));
    assert_eq!(json["ranker"]["last_probe_at"], Value::Null);

    // Passed: status "ok", with the timestamp of the probe that passed.
    let state = ServerState::new(test_config()).expect("server state");
    state
        .ranker_probe
        .record(RankerProbeResult {
            ok: true,
            reason: None,
            checked_at: "2026-07-27T09:15:00Z".to_string(),
        })
        .await;
    let (status, json) = get_health(router(state)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ranker"]["status"], Value::String("ok".into()));
    assert_eq!(
        json["ranker"]["last_probe_at"],
        Value::String("2026-07-27T09:15:00Z".into())
    );
    assert!(
        json["ranker"].get("reason").is_none(),
        "a passing probe carries no reason"
    );
}

// ── probe logging ───────────────────────────────────────────────────────────
//
// The Grafana rule `ranker-probe-degraded.yml` counts probe lines in Loki, and
// prod ships `RUST_LOG=info` (orchestrator.env.j2). A healthy probe logged at
// `debug!` is therefore invisible there, which is what forced the rule into a
// "count degraded lines in a window" shape that cleared 20 min late. These
// tests pin BOTH message texts the rule matches: change either literal and the
// alert silently stops working.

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

/// Lines captured so far that mention `needle` AND the stub's unique port, so
/// the tests in this binary cannot see each other's output.
fn captured_lines_for(needle: &str, port: &str) -> usize {
    let buf = log_capture();
    let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
    String::from_utf8_lossy(&guard)
        .lines()
        .filter(|l| l.contains(needle) && l.contains(port))
        .count()
}

fn probe_cfg(base_url: &str) -> radiobox_voice::VoiceConfig {
    radiobox_voice::VoiceConfig {
        ollama_base_url: base_url.to_string(),
        model: "gemma4:e4b".to_string(),
        keep_alive: "1m".to_string(),
        request_timeout_secs: 10,
    }
}

/// An Ollama stub whose `/api/chat` answers with `content`, and which records
/// its own base URL as a per-test discriminator in the log lines (the ranker
/// logs the target URL on failure; on success we scope by the probe index
/// instead — see below).
async fn spawn_chat_stub(content: &'static str) -> TestServer {
    let app = Router::new().route(
        "/api/chat",
        post(move || async move {
            Json(json!({
                "message": {"role": "assistant", "content": content},
                "done": true
            }))
        }),
    );
    spawn_server(app).await
}

// spec: log-aggregation/a-recovered-ranker-clears-the-alert-at-the-first-healthy-probe
#[tokio::test]
async fn a_passing_probe_logs_one_info_line_the_alert_rule_can_count() {
    let _ = log_capture();
    let stub = spawn_chat_stub("{\"index\": 1, \"reason\": \"exact\"}").await;

    // The healthy path carries no unique field, so scope by counting the
    // delta around our own probes rather than by a port.
    let buf = log_capture();
    let before = {
        let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&guard)
            .lines()
            .filter(|l| l.contains("ranker liveness probe ok"))
            .count()
    };

    for _ in 0..3 {
        let result =
            radiobox_orchestrator::ranker_probe::probe_once(&probe_cfg(&stub.base_url)).await;
        assert!(result.ok, "stubbed ranker answers correctly: {result:?}");
    }

    let after = {
        let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&guard)
            .lines()
            .filter(|l| l.contains("ranker liveness probe ok"))
            .count()
    };

    assert_eq!(
        after - before,
        3,
        "each passing probe must emit exactly one INFO line containing \
         `ranker liveness probe ok` — prod runs at RUST_LOG=info, and the \
         Grafana rule's \"B == 0 successes\" leg counts these lines. \
         Captured:\n{}",
        String::from_utf8_lossy(&buf.lock().unwrap_or_else(|e| e.into_inner()))
    );
}

#[tokio::test]
async fn the_degraded_message_text_the_alert_rule_matches_is_unchanged() {
    let _ = log_capture();
    // Port 1 is privileged and always refused; the refused URL appears in the
    // `reason` field, which makes the line identifiable.
    let state = Arc::new(radiobox_orchestrator::ranker_probe::RankerProbeState::default());
    let handle = tokio::spawn(radiobox_orchestrator::ranker_probe::run_ranker_probe(
        probe_cfg("http://127.0.0.1:1"),
        state.clone(),
        Arc::new(radiobox_orchestrator::ranker_probe::ToolCallProbeState::default()),
        std::time::Duration::from_millis(10),
        std::time::Duration::from_secs(3600),
    ));

    for _ in 0..50 {
        if state.snapshot().await.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    handle.abort();

    assert!(
        captured_lines_for("ranker liveness probe DEGRADED", "127.0.0.1:1") >= 1,
        "the degraded WARN must keep the literal message text \
         `ranker liveness probe DEGRADED` — ranker-probe-degraded.yml matches \
         it, and the orchestrator's coloured output makes `reason=` unmatchable"
    );
}

// spec: content-resolution/a-health-poll-never-invokes-the-tool-call-probe
#[tokio::test]
async fn health_poll_serves_the_cached_tool_call_outcome_without_inference() {
    let (ollama, chat_calls) = spawn_counting_ollama().await;

    // Same env confinement as `health_poll_never_invokes_the_ranker`: the
    // guard is released before any await.
    let state = {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
        let state = ServerState::new(test_config()).expect("server state");
        match previous {
            Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
        state
    };
    state
        .tool_call_probe
        .record(RankerProbeResult {
            ok: false,
            reason: Some("cached background outcome".to_string()),
            checked_at: "2026-07-27T08:00:00Z".to_string(),
        })
        .await;

    for _ in 0..5 {
        let (status, json) = get_health(router(state.clone())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json["tool_call"],
            json!({
                "status": "degraded",
                "last_probe_at": "2026-07-27T08:00:00Z",
                "reason": "cached background outcome",
            }),
            "/health must report exactly the cached last background outcome"
        );
    }

    assert_eq!(
        chat_calls.load(Ordering::SeqCst),
        0,
        "/health must never issue a tool-calling inference request itself"
    );
}

/// The `/health` body with the ranker block and the wall-clock fields
/// (`started_at`, each dependency's `last_check`) removed, so two states can
/// be compared on every other block.
fn without_ranker(mut json: Value) -> Value {
    let body = json.as_object_mut().expect("health body is an object");
    body.remove("ranker");
    for block in body.values_mut() {
        if let Some(block) = block.as_object_mut() {
            block.remove("started_at");
            block.remove("last_check");
        }
    }
    json
}

/// A server state whose other health blocks sit in their NON-degraded
/// values (a readable Spotify token, an ok tool-call probe), so that any
/// leak of the ranker's degraded outcome into another block shows up as a
/// changed value rather than hiding behind one that was already degraded.
async fn healthy_elsewhere_state(token_dir: &tempfile::TempDir) -> Arc<ServerState> {
    let token_path = token_dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "dummy-refresh-token",
            "client_id": "dummy-client-id",
            "obtained_at": 0,
            "scopes": "user-read-playback-state user-modify-playback-state",
        })
        .to_string(),
    )
    .expect("write token");
    let mut cfg = test_config();
    cfg.spotify_token_path = token_path;
    let state = ServerState::new(cfg).expect("server state");
    state
        .tool_call_probe
        .record(RankerProbeResult {
            ok: true,
            reason: None,
            checked_at: "2026-07-27T09:00:00Z".to_string(),
        })
        .await;
    state
}

// spec: content-resolution/degraded-ranker-leaves-the-health-response-successful
#[tokio::test]
async fn degraded_ranker_leaves_every_other_health_block_unchanged() {
    let token_dir = tempfile::tempdir().expect("tempdir");

    let baseline = healthy_elsewhere_state(&token_dir).await;
    let (baseline_status, baseline_json) = get_health(router(baseline)).await;
    assert_eq!(baseline_status, StatusCode::OK);
    // The comparison below only sees a leak if the baseline is healthy.
    assert_eq!(
        baseline_json["spotify"],
        json!({"configured": true, "degraded": false})
    );
    assert_eq!(baseline_json["tool_call"]["status"], json!("ok"));
    assert_eq!(baseline_json["orchestrator"]["running"], json!(true));

    let degraded = healthy_elsewhere_state(&token_dir).await;
    degraded
        .ranker_probe
        .record(RankerProbeResult {
            ok: false,
            reason: Some("ranker answered wrong".to_string()),
            checked_at: "2026-07-27T09:30:00Z".to_string(),
        })
        .await;
    let (status, json) = get_health(router(degraded)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["ranker"],
        json!({
            "status": "degraded",
            "last_probe_at": "2026-07-27T09:30:00Z",
            "reason": "ranker answered wrong",
        })
    );
    assert_eq!(
        without_ranker(json),
        without_ranker(baseline_json),
        "a degraded ranker must leave every other /health block as it was"
    );
}

/// A quiet window: nobody asked for on-demand content, so the ranker served
/// zero LLM-branch outcomes and the Loki fallback-rate rule (which needs ≥ 3)
/// stays silent. The ranker is nevertheless dead (its endpoint refuses), and
/// the background liveness probe alone must surface that on `/health` — the
/// rule's silence says nothing about ranker health.
// spec: log-aggregation/a-quiet-window-s-ranker-health-comes-from-the-liveness-probe
#[tokio::test]
async fn quiet_window_dead_ranker_reports_degraded_from_the_liveness_probe() {
    let state = ServerState::new(test_config()).expect("server state");

    // Before any probe tick: no traffic and no probe means no claim of health.
    let (_, json) = get_health(router(state.clone())).await;
    assert_ne!(
        json["ranker"]["status"],
        Value::String("ok".into()),
        "zero ranker traffic must never read as a healthy ranker"
    );

    // Dead ranker: port 1 is always refused. Only the probe touches it — no
    // ranking request is ever made in this window.
    let handle = tokio::spawn(radiobox_orchestrator::ranker_probe::run_ranker_probe(
        probe_cfg("http://127.0.0.1:1"),
        state.ranker_probe.clone(),
        state.tool_call_probe.clone(),
        std::time::Duration::from_millis(10),
        std::time::Duration::from_secs(3600),
    ));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while state.ranker_probe.snapshot().await.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the liveness probe never recorded an outcome"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    handle.abort();

    let (status, json) = get_health(router(state)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["ranker"]["status"],
        Value::String("degraded".into()),
        "with no ranker traffic to count, the liveness probe must still report \
         the dead ranker as degraded on /health: {json}"
    );
    assert!(
        json["ranker"]["last_probe_at"].is_string(),
        "degraded report comes from a probe that actually ran"
    );
}
