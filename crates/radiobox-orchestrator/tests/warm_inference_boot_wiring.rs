//! Boot-wiring smoke test for the inference warm-up loop.
//!
//! `voice_model_warmup.rs` drives `warm_inference_services` DIRECTLY, so
//! **every warm-up test stays green if the
//! `tokio::spawn(warm_inference_services(..))` line is deleted from
//! `run_server`** — the loop would simply never run and the first spoken
//! turn after a cold start would pay the full ~9.7k-token aggregator
//! prefill (the 2026-09-15 `ollama_unreachable` incident). That is the same
//! alive-but-dead wiring blind spot `ranker_probe_boot_wiring.rs` closes
//! for the probe, so the warm loop gets the equivalent test.
//!
//! This lives in its own binary on purpose: it mutates process-wide env
//! (`OLLAMA_BASE_URL`, the ranker-probe cadence knobs) and then `.await`s,
//! which would race any sibling test that builds a `ServerState`.

mod http_common;

use std::sync::{Arc, Mutex};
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

/// Is this `/api/chat` body the boot warm-up (`ollama::warmup_prefix`)
/// rather than some other caller hitting the same stub endpoint?
///
/// The ranker liveness probe posts to `/api/chat` too; it sends the probe
/// query as the user turn and `options.num_predict: 16`. Only the warm-up
/// sends the aggregator system prompt followed by a literal `"ping"` user
/// turn with a one-token budget, so that is what we match on.
fn is_aggregator_warm(body: &Value) -> bool {
    body["messages"][0]["role"] == json!("system")
        && body["messages"][1] == json!({"role": "user", "content": "ping"})
        && body["options"]["num_predict"] == json!(1)
        && body["tools"].is_array()
        && body["stream"] == json!(false)
}

#[tokio::test(flavor = "multi_thread")]
async fn run_server_wires_the_boot_warmup_so_ollama_is_prefilled_at_startup() {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let recorder = bodies.clone();

    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let recorder = recorder.clone();
                async move {
                    recorder.lock().unwrap().push(body);
                    Json(json!({
                        "message": {"role": "assistant", "content": ""},
                        "done": true
                    }))
                }
            }),
        );
    let ollama = spawn_server(app).await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    // Park the ranker probe well outside the test window so the only
    // `/api/chat` traffic the stub can see is the boot warm-up.
    std::env::set_var("RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS", "600");
    std::env::set_var("RADIOBOX_RANKER_PROBE_INTERVAL_SECS", "600");

    let port = free_port();
    let mut cfg = test_config();
    cfg.http_listen = format!("127.0.0.1:{port}");

    let server = tokio::spawn(radiobox_orchestrator::server::run_server(cfg));

    // `warm_inference_services` uses a `tokio::time::interval`, whose first
    // tick fires immediately, so the boot warm lands within a second of the
    // spawn regardless of WARM_INTERVAL. 10s is headroom for a loaded box
    // while still failing promptly when the spawn is missing.
    let deadline = Instant::now() + Duration::from_secs(10);
    let warm = loop {
        if let Some(body) = bodies
            .lock()
            .unwrap()
            .iter()
            .find(|b| is_aggregator_warm(b))
            .cloned()
        {
            break body;
        }
        assert!(
            Instant::now() < deadline,
            "Ollama never received the aggregator warm-up request at startup \
             — is the `tokio::spawn(warm_inference_services(..))` still wired \
             into run_server? Bodies seen: {:?}",
            bodies.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    // The warm must carry the REAL aggregator prefix, not a bare ping:
    // only a prefix-matching warm keeps the runner's KV cache holding
    // those tokens for the next turn.
    assert!(
        warm["messages"][0]["content"]
            .as_str()
            .is_some_and(|s| s.len() > 100),
        "boot warm must send the real aggregator system prompt: {warm:?}"
    );
    assert!(
        !warm["tools"].as_array().expect("tools array").is_empty(),
        "boot warm must send the aggregator tool schemas: {warm:?}"
    );
    assert!(
        warm["keep_alive"].is_string(),
        "boot warm must forward keep_alive so the model stays resident: {warm:?}"
    );

    server.abort();
}
