//! maths-and-conversions: picker-routed `/listen` turns driven end-to-end
//! with a stub gRPC ASR (fixed transcript) and a stub Ollama that answers
//! the skill picker with `maths` and records every `/api/chat` body. Each
//! test asserts the spoken text (captured at the Piper stub), the result
//! envelope in the `/listen` response, and the written activation record.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::PickerKind;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

struct StubAsr {
    transcript: &'static str,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.to_string(),
            dur_ms: 42,
            model_id: "stub-whisper".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

/// What the stub Ollama answers to the scoped (tools-bearing) maths call.
#[derive(Clone)]
enum ScopedReply {
    /// A `calculate` tool call carrying this expression.
    Calculate(&'static str),
    /// Empty content and no tool call.
    Empty,
}

/// Stub Ollama: a request without `tools` is the skill picker (answered
/// `maths`); a request with `tools` is the scoped maths extraction. Every
/// request body is recorded.
async fn spawn_maths_ollama(scoped: ScopedReply) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let tracked = bodies.clone();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                let scoped = scoped.clone();
                async move {
                    let has_tools = body.get("tools").is_some();
                    tracked.lock().expect("ollama bodies lock").push(body);
                    let message = if !has_tools {
                        json!({ "role": "assistant", "content": "maths" })
                    } else {
                        match scoped {
                            ScopedReply::Calculate(expression) => json!({
                                "role": "assistant",
                                "content": "",
                                "tool_calls": [{
                                    "function": {
                                        "name": "calculate",
                                        "arguments": {
                                            "expression": expression,
                                            "heard_text": "two thousand four hundred and seventeen divided by three"
                                        }
                                    }
                                }]
                            }),
                            ScopedReply::Empty => json!({ "role": "assistant", "content": "" }),
                        }
                    };
                    Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
                }
            }),
        );
    (spawn_server(router).await, bodies)
}

async fn await_activation_json(dir: &std::path::Path) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                return serde_json::from_slice(&bytes).expect("parse json");
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "activation record never written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

struct Turn {
    body: Value,
    record: Value,
    spoken: Vec<String>,
}

/// Drive one `/listen` turn hearing `transcript`, with Ollama at
/// `ollama_url` and the (LLM) skill picker on. TTS goes to a Piper stub
/// that captures the spoken text.
async fn listen(transcript: &'static str, ollama_url: &str) -> Turn {
    listen_with(transcript, ollama_url, |_| {}).await
}

/// As [`listen`], with `tweak` applied to the config last.
async fn listen_with(
    transcript: &'static str,
    ollama_url: &str,
    tweak: impl FnOnce(&mut Config),
) -> Turn {
    std::env::set_var("OLLAMA_BASE_URL", ollama_url);
    let (piper, spoken) = spawn_piper_capturing_text().await;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = config_with_tts_satellite(&piper.base_url, "http://127.0.0.1:1");
    cfg.skill_picker_enabled = true;
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;
    tweak(&mut cfg);

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-maths-spoken",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body");
    let body: Value = serde_json::from_slice(&bytes).expect("listen json");
    let record = await_activation_json(tmp.path()).await;
    let spoken = spoken.lock().expect("piper text lock").clone();
    Turn {
        body,
        record,
        spoken,
    }
}

fn scoped_calls(bodies: &Arc<Mutex<Vec<Value>>>) -> Vec<Value> {
    bodies
        .lock()
        .expect("ollama bodies lock")
        .iter()
        .filter(|b| b.get("tools").is_some())
        .cloned()
        .collect()
}

fn tool_names(call: &Value) -> Vec<String> {
    call["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

// spec: maths-and-conversions/gemma-fallback-handles-a-long-tail-phrasing-the-parser-misses
#[tokio::test]
async fn maths_long_tail_phrasing_falls_back_to_scoped_gemma_and_evaluates() {
    let _guard = env_guard();
    let (ollama, bodies) = spawn_maths_ollama(ScopedReply::Calculate("2417/3")).await;
    let turn = listen(
        "what is two thousand four hundred and seventeen divided by three",
        &ollama.base_url,
    )
    .await;

    let scoped = scoped_calls(&bodies);
    assert_eq!(scoped.len(), 1, "exactly one scoped maths call: {scoped:?}");
    assert_eq!(
        tool_names(&scoped[0]),
        vec!["calculate".to_string(), "convert".to_string()]
    );
    assert_eq!(turn.body["result"]["state"], json!("ok"), "{}", turn.body);
    assert_eq!(turn.body["result"]["expression"], json!("2417/3"), "{}", turn.body);
    let result = turn.body["result"]["result"].as_f64().expect("numeric result");
    assert!((result - 2417.0 / 3.0).abs() < 1e-9, "{}", turn.body);
    assert_eq!(turn.spoken.len(), 1, "{:?}", turn.spoken);
    assert!(turn.spoken[0].ends_with(" is 805.7."), "{:?}", turn.spoken);
    assert_eq!(turn.record["intent"]["via"], json!("llm"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(turn.record["outcome"], json!("success"), "{}", turn.record);
}

// spec: maths-and-conversions/recipe-scaling-request-returns-only-the-scale-factor
#[tokio::test]
async fn maths_recipe_scaling_speaks_only_the_scale_factor_as_success() {
    let _guard = env_guard();
    let (ollama, bodies) = spawn_maths_ollama(ScopedReply::Empty).await;
    let turn = listen("scale this recipe from 4 to 6 servings", &ollama.base_url).await;

    // The parser matched (ratio shape): no scoped Gemma call at all.
    assert!(scoped_calls(&bodies).is_empty());
    assert_eq!(turn.record["intent"]["via"], json!("regex"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["expression"], json!("6/4"), "{}", turn.record);
    assert_eq!(
        turn.spoken,
        vec!["multiply everything by 1.5.".to_string()]
    );
    // No ingredient enumeration: the result carries only the calculation.
    let mut keys: Vec<&String> = turn.body["result"]
        .as_object()
        .expect("result object")
        .keys()
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec!["command", "expression", "result", "spoken", "state"],
        "{}",
        turn.body
    );
    assert_eq!(turn.record["outcome"], json!("success"), "{}", turn.record);
}

/// Nothing answers off-box: Ollama, the resolver and the satellite are all
/// unreachable ports. The skill picker runs as prod configures it (hybrid,
/// committed classifier weights, 0.6 threshold), so routing is in-process.
// spec: maths-and-conversions/maths-works-with-no-network
#[tokio::test]
async fn maths_parser_question_is_answered_and_spoken_with_no_network() {
    let _guard = env_guard();
    let unreachable = "http://127.0.0.1:1";
    let turn = listen_with("what is twenty percent of eighty", unreachable, |cfg| {
        cfg.resolver_url = unreachable.to_string();
        cfg.skill_picker_kind = PickerKind::Hybrid;
        cfg.skill_picker_weights_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("picker_weights.json");
        cfg.skill_picker_confidence_threshold = 0.6;
    })
    .await;

    assert_eq!(turn.body["result"]["state"], json!("ok"), "{}", turn.body);
    assert_eq!(turn.body["result"]["command"], json!("calculate"), "{}", turn.body);
    let result = turn.body["result"]["result"].as_f64().expect("numeric result");
    assert!((result - 16.0).abs() < 1e-9, "{}", turn.body);
    assert_eq!(turn.spoken.len(), 1, "{:?}", turn.spoken);
    assert!(turn.spoken[0].ends_with(" is 16."), "{:?}", turn.spoken);
    assert_eq!(turn.record["intent"]["via"], json!("regex"), "{}", turn.record);
    assert_eq!(turn.record["outcome"], json!("success"), "{}", turn.record);
}
