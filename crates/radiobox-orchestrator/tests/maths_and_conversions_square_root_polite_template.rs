//! maths-and-conversions: "what's the square root of 144" is out of scope.
//!
//! The deterministic parser does not match it, so the picker-routed turn
//! falls to the scoped Gemma call. Both branches the spec allows are
//! driven end to end through `/listen` (stub ASR, stub Ollama, Piper stub
//! capturing the spoken text): Gemma returning empty speaks the polite
//! fallback template, and Gemma returning `calculate("sqrt(144)")` is
//! rejected by the evaluator and speaks "I couldn't work that out.". Either
//! way the activation record's `outcome` is `refused`.

mod http_common;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::maths::parser;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const POLITE_FALLBACK: &str = "I can do arithmetic and conversions, but I didn't catch that one.";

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

/// Counts of the two kinds of `/api/chat` call the stub Ollama saw.
#[derive(Default)]
struct OllamaCalls {
    picker: usize,
    scoped: usize,
}

/// Ollama stub: the picker call (no `tools`) is answered `maths`; the scoped
/// maths call (carries `tools`) is answered with `tool_call` when given, or
/// with empty content and no tool call when `None`.
async fn spawn_maths_ollama(tool_call: Option<Value>) -> (TestServer, Arc<Mutex<OllamaCalls>>) {
    let calls = Arc::new(Mutex::new(OllamaCalls::default()));
    let tracked = calls.clone();
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                let tool_call = tool_call.clone();
                async move {
                    if body.get("tools").is_none() {
                        tracked.lock().unwrap().picker += 1;
                        return Json(json!({
                            "message": { "role": "assistant", "content": "maths" },
                            "done": true,
                            "done_reason": "stop"
                        }));
                    }
                    tracked.lock().unwrap().scoped += 1;
                    let message = match tool_call {
                        Some(call) => json!({
                            "role": "assistant",
                            "content": "",
                            "tool_calls": [{ "function": call }]
                        }),
                        None => json!({ "role": "assistant", "content": "" }),
                    };
                    Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
                }
            }),
        );
    (spawn_server(router).await, calls)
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
    /// The skill's result envelope from the `/listen` response body.
    result: Value,
    record: Value,
    spoken: Vec<String>,
    calls: Arc<Mutex<OllamaCalls>>,
}

/// Drive one picker-enabled `/listen` turn; caller holds the env guard.
async fn listen_turn(transcript: &'static str, scoped_reply: Option<Value>) -> Turn {
    let (ollama, calls) = spawn_maths_ollama(scoped_reply).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (piper, texts) = spawn_piper_capturing_text().await;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = config_with_tts_satellite(&piper.base_url, "http://127.0.0.1:1");
    cfg.skill_picker_enabled = true;
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-maths-square-root",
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
        .expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json");
    let result = body["result"].clone();
    let record = await_activation_json(tmp.path()).await;
    let spoken = texts.lock().unwrap().clone();
    drop(ollama);
    drop(piper);
    Turn {
        result,
        record,
        spoken,
        calls,
    }
}

const UTTERANCE: &str = "what's the square root of 144";

// spec: maths-and-conversions/square-root-request-polite-template
#[test]
fn square_root_request_is_not_matched_by_the_parser() {
    assert!(parser::parse_maths(UTTERANCE).is_none());
}

// spec: maths-and-conversions/square-root-request-polite-template
#[tokio::test]
async fn square_root_request_with_empty_gemma_reply_speaks_fallback_template_and_records_refused() {
    let _guard = env_guard();
    let turn = listen_turn(UTTERANCE, None).await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 1, "{}", turn.record);
    assert_eq!(turn.record["intent"]["skill"], json!("maths"), "{}", turn.record);
    assert_eq!(turn.result["state"], json!("fallback_template"), "{}", turn.result);
    assert_eq!(turn.spoken, vec![POLITE_FALLBACK.to_string()]);
    assert_eq!(turn.record["outcome"], json!("refused"), "{}", turn.record);
}

// spec: maths-and-conversions/square-root-request-polite-template
#[tokio::test]
async fn square_root_request_with_rejected_sqrt_expression_speaks_could_not_work_out_and_records_refused() {
    let _guard = env_guard();
    let turn = listen_turn(
        UTTERANCE,
        Some(json!({
            "name": "calculate",
            "arguments": { "expression": "sqrt(144)", "heard_text": "the square root of 144" }
        })),
    )
    .await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 1, "{}", turn.record);
    assert_eq!(turn.record["intent"]["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["expression"], json!("sqrt(144)"));
    assert_eq!(turn.result["state"], json!("evaluation_failed"), "{}", turn.result);
    assert_eq!(turn.spoken, vec!["I couldn't work that out.".to_string()]);
    assert_eq!(turn.record["outcome"], json!("refused"), "{}", turn.record);
}
