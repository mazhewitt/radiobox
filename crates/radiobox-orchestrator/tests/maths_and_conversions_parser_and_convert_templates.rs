//! maths-and-conversions: parser-matched calculate turns and evaluated
//! convert turns, driven end-to-end through `/listen` with a stub gRPC ASR
//! (fixed transcript), a stub Ollama that answers the skill picker with
//! `maths` (and, for convert turns, the scoped call with a fixed `convert`
//! tool call), and a Piper stub that captures what is spoken. Also checks
//! the deterministic backends (`evaluate_expression`, `convert`) directly.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::maths::{convert, density_g_per_cup, evaluate_expression};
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

/// Stub Ollama: a request without `tools` is the skill picker (answered
/// `maths`); a request with `tools` is the scoped maths call, answered with
/// a `convert` tool call carrying `convert_args` (or empty content when
/// `None`). Every request body is recorded.
async fn spawn_maths_ollama(convert_args: Option<Value>) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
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
                let convert_args = convert_args.clone();
                async move {
                    let has_tools = body.get("tools").is_some();
                    tracked.lock().expect("ollama bodies lock").push(body);
                    let message = match (has_tools, convert_args) {
                        (false, _) => json!({ "role": "assistant", "content": "maths" }),
                        (true, Some(args)) => json!({
                            "role": "assistant",
                            "content": "",
                            "tool_calls": [{
                                "function": { "name": "convert", "arguments": args }
                            }]
                        }),
                        (true, None) => json!({ "role": "assistant", "content": "" }),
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
    /// Every `/api/chat` body Ollama received during the turn.
    chats: Vec<Value>,
}

/// Drive one `/listen` turn hearing `transcript`, with the LLM skill picker
/// on and TTS captured at a Piper stub.
async fn listen(transcript: &'static str, convert_args: Option<Value>) -> Turn {
    let (ollama, bodies) = spawn_maths_ollama(convert_args).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (piper, spoken) = spawn_piper_capturing_text().await;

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
            "rb-maths-templates",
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
    let chats = bodies.lock().expect("ollama bodies lock").clone();
    Turn {
        body,
        record,
        spoken,
        chats,
    }
}

/// The parser matched: the only Ollama call is the skill picker (no tools),
/// so there is neither a scoped extraction call nor a prose (`chat_text`)
/// call after the result.
fn assert_only_picker_call(turn: &Turn) {
    assert_eq!(turn.chats.len(), 1, "only the picker call: {:?}", turn.chats);
    assert!(turn.chats[0].get("tools").is_none(), "{:?}", turn.chats);
}

// spec: maths-and-conversions/calculate-result-is-spoken-via-template
#[tokio::test]
async fn maths_calculate_percent_of_is_spoken_via_template_without_llm_prose() {
    let _guard = env_guard();
    let turn = listen("twenty percent of eighty", None).await;

    assert_eq!(turn.record["intent"]["args"]["expression"], json!("(20/100)*80"), "{}", turn.record);
    assert_eq!(turn.body["result"]["result"].as_f64(), Some(16.0), "{}", turn.body);
    assert_eq!(turn.body["result"]["spoken"], json!("twenty percent of eighty is 16."));
    // dispatch_confirmation sent that string to TTS.
    assert_eq!(turn.spoken, vec!["twenty percent of eighty is 16.".to_string()]);
    assert_eq!(turn.record["intent"]["via"], json!("regex"), "{}", turn.record);
    assert_only_picker_call(&turn);
}

// spec: maths-and-conversions/parser-handles-triple-1-and-a-half-cups
#[tokio::test]
async fn maths_parser_triple_one_and_a_half_cups_speaks_unit_in_expression() {
    let _guard = env_guard();
    let turn = listen("triple 1 and a half cups", None).await;

    assert_eq!(turn.record["intent"]["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["expression"], json!("3*1.5"), "{}", turn.record);
    assert_eq!(
        turn.record["intent"]["args"]["heard_text"],
        json!("triple 1 and a half cups"),
        "{}",
        turn.record
    );
    assert_eq!(turn.spoken, vec!["triple 1 and a half cups is 4.5.".to_string()]);
    assert_eq!(turn.record["intent"]["via"], json!("regex"), "{}", turn.record);
    assert_only_picker_call(&turn);
}

// spec: maths-and-conversions/parser-handles-halve-350-grams
#[tokio::test]
async fn maths_parser_halve_350_grams_speaks_unit_in_expression() {
    let _guard = env_guard();
    let turn = listen("halve 350 grams", None).await;

    assert_eq!(turn.record["intent"]["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["expression"], json!("350/2"), "{}", turn.record);
    assert_eq!(
        turn.record["intent"]["args"]["heard_text"],
        json!("halve 350 grams"),
        "{}",
        turn.record
    );
    assert_eq!(turn.record["intent"]["via"], json!("regex"), "{}", turn.record);
    assert_eq!(turn.spoken, vec!["halve 350 grams is 175.".to_string()]);
    assert_only_picker_call(&turn);
}

// spec: maths-and-conversions/operator-precedence-follows-arithmetic-rules
#[test]
fn maths_evaluator_applies_operator_precedence() {
    assert_eq!(evaluate_expression("3+4*5").expect("evaluates"), 23.0);
}

// spec: maths-and-conversions/operator-precedence-follows-arithmetic-rules
#[tokio::test]
async fn maths_precedence_correct_answer_is_spoken_for_gemma_expression() {
    // The binary-only parser misses "3 plus 4 times 5"; Gemma hands the
    // backend "3+4*5" and the user hears 23, not 35.
    let _guard = env_guard();
    let (ollama, _bodies) = spawn_calculate_ollama("3+4*5").await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let turn = listen_with_running_ollama("3 plus 4 times 5").await;

    assert_eq!(turn.record["intent"]["via"], json!("llm"), "{}", turn.record);
    assert_eq!(turn.body["result"]["expression"], json!("3+4*5"), "{}", turn.body);
    assert_eq!(turn.body["result"]["result"].as_f64(), Some(23.0), "{}", turn.body);
    assert_eq!(turn.spoken.len(), 1, "{:?}", turn.spoken);
    assert!(turn.spoken[0].ends_with(" is 23."), "{:?}", turn.spoken);
}

// spec: maths-and-conversions/stick-of-butter-resolves-to-113-g
#[tokio::test]
async fn maths_convert_one_stick_to_grams_is_113_and_spoken() {
    assert_eq!(convert(1.0, "stick", "g", None).expect("stick -> g"), 113.0);

    let _guard = env_guard();
    let turn = listen(
        "please tell me the weight of a stick",
        Some(json!({
            "value": 1,
            "from_unit": "stick",
            "to_unit": "g",
            "heard_text": "please tell me the weight of a stick"
        })),
    )
    .await;

    assert_eq!(turn.body["result"]["command"], json!("convert"), "{}", turn.body);
    assert_eq!(turn.body["result"]["result"].as_f64(), Some(113.0), "{}", turn.body);
    assert_eq!(turn.spoken, vec!["1 stick is 113 grams.".to_string()]);
}

// spec: maths-and-conversions/cup-of-flour-weighs-125-g
#[tokio::test]
async fn maths_convert_cup_of_flour_uses_density_125_and_is_spoken() {
    assert_eq!(density_g_per_cup("flour"), Some(125.0));
    assert_eq!(convert(1.0, "cup", "g", Some("flour")).expect("cup flour -> g"), 125.0);

    let _guard = env_guard();
    let turn = listen(
        "please tell me the weight of some flour",
        Some(json!({
            "value": 1,
            "from_unit": "cup",
            "to_unit": "g",
            "ingredient": "flour",
            "heard_text": "please tell me the weight of some flour"
        })),
    )
    .await;

    assert_eq!(turn.body["result"]["command"], json!("convert"), "{}", turn.body);
    assert_eq!(turn.body["result"]["ingredient"], json!("flour"), "{}", turn.body);
    assert_eq!(turn.body["result"]["result"].as_f64(), Some(125.0), "{}", turn.body);
    assert_eq!(turn.spoken, vec!["1 cup of flour is 125 grams.".to_string()]);
}

/// Stub Ollama answering the picker with `maths` and the scoped call with a
/// `calculate` tool call carrying `expression`.
async fn spawn_calculate_ollama(expression: &'static str) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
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
                async move {
                    let has_tools = body.get("tools").is_some();
                    tracked.lock().expect("ollama bodies lock").push(body);
                    let message = if has_tools {
                        json!({
                            "role": "assistant",
                            "content": "",
                            "tool_calls": [{
                                "function": {
                                    "name": "calculate",
                                    "arguments": { "expression": expression, "heard_text": "3 plus 4 times 5" }
                                }
                            }]
                        })
                    } else {
                        json!({ "role": "assistant", "content": "maths" })
                    };
                    Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
                }
            }),
        );
    (spawn_server(router).await, bodies)
}

/// As [`listen`], against the Ollama already set in `OLLAMA_BASE_URL`.
async fn listen_with_running_ollama(transcript: &'static str) -> Turn {
    let (piper, spoken) = spawn_piper_capturing_text().await;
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
            "rb-maths-precedence",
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
        chats: Vec::new(),
    }
}
