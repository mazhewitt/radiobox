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

/// An in-process ASR gRPC server recording the `turn_id` of every
/// transcription it serves. The warm-up sends an empty `turn_id`.
#[derive(Clone, Default)]
struct AsrRecorder {
    turn_ids: Arc<Mutex<Vec<String>>>,
}

#[tonic::async_trait]
impl radiobox_asr_client::proto::asr_server::Asr for AsrRecorder {
    async fn transcribe(
        &self,
        request: tonic::Request<radiobox_asr_client::proto::TranscribeRequest>,
    ) -> Result<tonic::Response<radiobox_asr_client::TranscribeResponse>, tonic::Status> {
        self.turn_ids
            .lock()
            .unwrap()
            .push(request.into_inner().turn_id);
        Ok(tonic::Response::new(radiobox_asr_client::TranscribeResponse {
            transcript: String::new(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

impl AsrRecorder {
    async fn start() -> (Self, String) {
        let stub = Self::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ASR stub");
        let addr = listener.local_addr().expect("ASR stub addr");
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let service = radiobox_asr_client::proto::asr_server::AsrServer::new(stub.clone());
        tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(service)
                .serve_with_incoming(incoming)
                .await
                .unwrap()
        });
        (stub, format!("http://{addr}"))
    }
}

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

// spec: inference-warmth/warm-runs-at-startup
#[tokio::test(flavor = "multi_thread")]
async fn run_server_wires_the_boot_warmup_so_ollama_is_prefilled_at_startup() {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let recorder = bodies.clone();
    // The gemma warm is held open until the test releases it, so the
    // listener check below runs while warming is provably incomplete.
    let (release_tx, release_rx) = tokio::sync::watch::channel(false);

    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let recorder = recorder.clone();
                let mut release = release_rx.clone();
                async move {
                    recorder.lock().unwrap().push(body);
                    let _ = release.wait_for(|released| *released).await;
                    Json(json!({
                        "message": {"role": "assistant", "content": ""},
                        "done": true
                    }))
                }
            }),
        );
    let ollama = spawn_server(app).await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let port = free_port();
    let mut cfg = test_config();
    // Park the ranker probe well outside the test window so the only
    // `/api/chat` traffic the stub can see is the boot warm-up.
    cfg.subsystems.ranker_probe_initial_delay = Duration::from_secs(600);
    cfg.subsystems.ranker_probe_interval = Duration::from_secs(600);
    cfg.http_listen = format!("127.0.0.1:{port}");
    let (asr, asr_url) = AsrRecorder::start().await;
    cfg.asr_url = asr_url;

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

    // The gemma warm is still held open, yet the HTTP listener must answer:
    // opening it is not blocked on warm completion.
    let http = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let answered = http
            .get(format!("http://127.0.0.1:{port}/no-such-route"))
            .timeout(Duration::from_secs(1))
            .send()
            .await
            .is_ok();
        if answered {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "HTTP listener did not open while the startup warm was still in flight"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !*release_tx.borrow(),
        "the gemma warm must still be pending when the listener answers"
    );

    // Let the gemma warm complete; the same startup tick then warms ASR.
    release_tx.send(true).expect("release the gemma warm");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !asr.turn_ids.lock().unwrap().iter().any(|id| id.is_empty()) {
        assert!(
            Instant::now() < deadline,
            "the ASR server never received the startup warm-up transcription"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    server.abort();
}
