//! Boot-wiring smoke test for the ranker liveness probe.
//!
//! Every other probe test drives `probe_once` / `run_ranker_probe` directly or
//! pokes `ServerState` by hand, so **all of them stay green if the
//! `tokio::spawn(run_ranker_probe(..))` line is deleted from `run_server`** —
//! `/health` would just report `unknown` forever. That is precisely the
//! alive-but-dead health-probe class this whole change exists to close, applied
//! to the probe's own wiring, so it gets a test.
//!
//! This is the only test in its own binary on purpose: it mutates
//! process-wide env (`OLLAMA_BASE_URL`, the cadence knobs) and then `.await`s,
//! which would race any sibling test that builds a `ServerState`.

mod http_common;

use std::time::{Duration, Instant};

use axum::routing::{get, post};
use axum::{http::StatusCode, Json, Router};
use http_common::*;
use serde_json::{json, Value};

/// Claim a free port, then release it so `run_server` can bind it.
/// `run_server` binds internally and never reports its address, so there is
/// no way to hand it an ephemeral `:0` and learn the port afterwards.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe listener");
    let port = listener.local_addr().expect("probe listener addr").port();
    drop(listener);
    port
}

/// Ollama stub answering both the reachability probe (`/api/tags`) and the
/// ranker call (`/api/chat`) with a valid in-range index.
async fn spawn_ollama_stub() -> TestServer {
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(|| async {
                Json(json!({
                    "message": {"role": "assistant", "content": "{\"index\": 1, \"reason\": \"ok\"}"},
                    "done": true
                }))
            }),
        );
    spawn_server(app).await
}

async fn health(base_url: &str) -> Option<Value> {
    let resp = reqwest::get(format!("{base_url}/health")).await.ok()?;
    resp.json().await.ok()
}

// spec: content-resolution/a-working-ranker-reports-healthy
#[tokio::test]
async fn run_server_wires_the_background_probe_so_health_goes_unknown_then_ok() {
    let ollama = spawn_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let port = free_port();
    let mut cfg = test_config();
    // 2s is comfortably longer than the boot + first-poll path below, so the
    // "unknown" observation is not a race, and short enough to keep the test
    // quick. The knob being honoured here is itself part of what's covered.
    cfg.subsystems.ranker_probe_initial_delay = Duration::from_secs(2);
    cfg.subsystems.ranker_probe_interval = Duration::from_secs(1);
    cfg.http_listen = format!("127.0.0.1:{port}");
    let base_url = format!("http://127.0.0.1:{port}");

    let server = tokio::spawn(radiobox_orchestrator::server::run_server(cfg));

    // Wait for the listener, then take the FIRST health reading.
    let deadline = Instant::now() + Duration::from_secs(10);
    let first = loop {
        assert!(
            Instant::now() < deadline,
            "orchestrator never served /health"
        );
        if let Some(body) = health(&base_url).await {
            break body;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert_eq!(
        first["ranker"]["status"], "unknown",
        "before the initial delay elapses the probe has not run, and an \
         unrun probe must never read as healthy"
    );
    assert_eq!(first["ranker"]["last_probe_at"], Value::Null);

    // ...and then it must flip to ok on its own, with no further requests
    // from us. This is the assertion that fails if the spawn is deleted.
    // 10s: the probe is due at ~2s (initial delay) and re-ticks every 1s, so
    // this is generous headroom on a loaded CI box while still failing
    // reasonably promptly when the spawn is missing entirely.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(body) = health(&base_url).await {
            if body["ranker"]["status"] == "ok" {
                assert!(
                    body["ranker"]["last_probe_at"].is_string(),
                    "a passed probe stamps its timestamp"
                );
                break;
            }
            assert_ne!(
                body["ranker"]["status"], "degraded",
                "the stub answers correctly, so a degraded probe is a real \
                 failure, not a timing artefact: {body:?}"
            );
        }
        assert!(
            Instant::now() < deadline,
            "/health never reported a completed ranker probe — is the \
             `tokio::spawn(run_ranker_probe(..))` still wired into run_server?"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    server.abort();
}
