//! maths-and-conversions: end-to-end `/listen` turns that pin what the maths
//! skill SPEAKS, the result envelope `state`, and the activation record's
//! `intent.via` / `outcome`.
//!
//! Each turn runs against a stub gRPC ASR returning a fixed transcript, a
//! stub Ollama whose skill-picker call answers `maths` (the picker sends no
//! `tools`; the scoped maths call always does), and a Piper stub capturing
//! the `/speak` text so the spoken template is asserted at the TTS call.

mod http_common;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::maths::MathsSkill;
use radiobox_orchestrator::skills::OrchestratorContext;
use radiobox_voice::skill::{Skill, Utterance};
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

// spec: maths-and-conversions/maths-utterance-never-claims-at-the-regex-layer
#[tokio::test]
async fn maths_utterances_never_claim_and_route_through_the_picker() {
    let _guard = env_guard();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
    let state = ServerState::new(test_config()).expect("state");
    let ctx = OrchestratorContext::new(state);
    for text in [
        "what's twenty percent of eighty",
        "how many grams in a cup of butter",
        "convert 200 grams to ounces",
        "3 plus 4",
        "how many cups in 500 ml",
    ] {
        let claim = MathsSkill::new().claim(&ctx, &Utterance::text(text)).await;
        assert!(claim.is_none(), "maths claimed {text:?} at the regex layer");
    }

    // Router side: a maths utterance reaches the picker phase (one picker
    // call) and dispatches to maths, rather than a Claimed dispatch.
    let turn = listen_turn("how many grams in a cup of butter", None).await;
    assert_eq!(turn.calls.lock().unwrap().picker, 1, "{}", turn.record);
    assert_eq!(turn.record["intent"]["skill"], json!("maths"), "{}", turn.record);
}

// spec: maths-and-conversions/calculate-3-4-250-returns-187-5
#[tokio::test]
async fn calculate_three_quarters_of_250_speaks_187_point_5_with_state_ok() {
    let _guard = env_guard();
    let turn = listen_turn(
        "what is three quarters times two hundred and fifty please",
        Some(json!({
            "name": "calculate",
            "arguments": { "expression": "(3/4)*250", "heard_text": "three quarters of 250" }
        })),
    )
    .await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 1, "{}", turn.record);
    assert_eq!(turn.record["intent"]["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["expression"], json!("(3/4)*250"));
    assert_eq!(turn.result["state"], json!("ok"), "{}", turn.result);
    assert_eq!(turn.result["result"], json!(187.5), "{}", turn.result);
    assert_eq!(turn.record["outcome"], json!("success"), "{}", turn.record);
    assert_eq!(turn.spoken, vec!["three quarters of 250 is 187.5.".to_string()]);
}

// spec: maths-and-conversions/division-by-zero-is-handled-gracefully
#[tokio::test]
async fn division_by_zero_speaks_polite_template_with_state_evaluation_failed() {
    let _guard = env_guard();
    let turn = listen_turn(
        "what is five over nothing at all",
        Some(json!({
            "name": "calculate",
            "arguments": { "expression": "5/0", "heard_text": "five divided by zero" }
        })),
    )
    .await;

    assert_eq!(turn.record["intent"]["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["expression"], json!("5/0"));
    assert_eq!(turn.result["state"], json!("evaluation_failed"), "{}", turn.result);
    assert!(turn.result["error"].as_str().is_some_and(|e| !e.is_empty()), "{}", turn.result);
    assert_eq!(turn.record["outcome"], json!("refused"), "{}", turn.record);
    assert!(turn.record["error"].is_null(), "{}", turn.record);
    assert_eq!(turn.spoken, vec!["I couldn't work that out.".to_string()]);
}

// spec: maths-and-conversions/convert-result-is-spoken-via-template
#[tokio::test]
async fn convert_200_grams_to_ounces_speaks_one_decimal_template() {
    let _guard = env_guard();
    let turn = listen_turn("convert 200 grams to ounces", None).await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 0, "parser path, no scoped call");
    assert_eq!(turn.record["intent"]["command"], json!("convert"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["from_unit"], json!("g"));
    assert_eq!(turn.record["intent"]["args"]["to_unit"], json!("oz"));
    let result = turn.result["result"].as_f64().expect("numeric result");
    assert!((result - 7.05).abs() < 0.01, "{}", turn.result);
    assert_eq!(turn.record["outcome"], json!("success"), "{}", turn.record);
    // 200 g = 7.05 oz, spoken rounded to one decimal.
    assert_eq!(turn.spoken, vec!["200 grams is 7.1 ounces.".to_string()]);
}

// spec: maths-and-conversions/gemma-fallback-returns-empty-polite-template
#[tokio::test]
async fn gemma_fallback_empty_reply_speaks_polite_template_and_is_refused() {
    let _guard = env_guard();
    let turn = listen_turn("what is two thousand four hundred and seventeen divided by three", None).await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 1, "parser must miss: {}", turn.record);
    assert_eq!(turn.record["intent"]["skill"], json!("maths"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["via"], json!("llm"), "{}", turn.record);
    assert_eq!(turn.result["state"], json!("fallback_template"), "{}", turn.result);
    assert_eq!(turn.record["outcome"], json!("refused"), "{}", turn.record);
    assert_eq!(turn.spoken, vec![POLITE_FALLBACK.to_string()]);
}

// spec: maths-and-conversions/how-many-grams-in-a-cup-of-butter
#[tokio::test]
async fn how_many_grams_in_a_cup_of_butter_is_227_via_regex() {
    let _guard = env_guard();
    let turn = listen_turn("how many grams in a cup of butter", None).await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 0, "parser path, no scoped call");
    let intent = &turn.record["intent"];
    assert_eq!(intent["skill"], json!("maths"), "{}", turn.record);
    assert_eq!(intent["via"], json!("regex"), "{}", turn.record);
    assert_eq!(intent["command"], json!("convert"), "{}", turn.record);
    assert_eq!(intent["args"]["value"], json!(1.0));
    assert_eq!(intent["args"]["from_unit"], json!("cup"));
    assert_eq!(intent["args"]["to_unit"], json!("g"));
    assert_eq!(intent["args"]["ingredient"], json!("butter"));
    assert_eq!(turn.result["state"], json!("ok"), "{}", turn.result);
    assert_eq!(turn.result["result"], json!(227.0), "{}", turn.result);
    assert_eq!(turn.record["outcome"], json!("success"), "{}", turn.record);
    assert_eq!(turn.spoken, vec!["1 cup of butter is 227 grams.".to_string()]);
}

// spec: maths-and-conversions/parser-handles-twenty-percent-of-eighty-without-calling-gemma
#[tokio::test]
async fn twenty_percent_of_eighty_is_parsed_via_regex_with_no_scoped_ollama_call() {
    let _guard = env_guard();
    let turn = listen_turn("twenty percent of eighty", None).await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 0, "parser path, no scoped call");
    let intent = &turn.record["intent"];
    assert_eq!(intent["skill"], json!("maths"), "{}", turn.record);
    assert_eq!(intent["via"], json!("regex"), "{}", turn.record);
    assert_eq!(intent["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(intent["args"]["expression"], json!("(20/100)*80"), "{}", turn.record);
    assert_eq!(intent["args"]["heard_text"], json!("twenty percent of eighty"), "{}", turn.record);
    assert_eq!(turn.result["state"], json!("ok"), "{}", turn.result);
    assert_eq!(turn.spoken, vec!["twenty percent of eighty is 16.".to_string()]);
}

// spec: maths-and-conversions/recipe-scaling-ratio-shape-returns-the-bare-scale-factor
#[tokio::test]
async fn scale_recipe_from_4_to_6_servings_speaks_bare_scale_factor_via_regex() {
    let _guard = env_guard();
    let utterance = "scale this recipe from 4 to 6 servings";
    let turn = listen_turn(utterance, None).await;

    assert_eq!(turn.calls.lock().unwrap().scoped, 0, "parser path, no scoped call");
    let intent = &turn.record["intent"];
    assert_eq!(intent["via"], json!("regex"), "{}", turn.record);
    assert_eq!(intent["command"], json!("calculate"), "{}", turn.record);
    assert_eq!(intent["args"]["expression"], json!("6/4"), "{}", turn.record);
    assert_eq!(intent["args"]["heard_text"], json!(utterance), "{}", turn.record);
    assert_eq!(turn.result["result"], json!(1.5), "{}", turn.result);
    let keys: Vec<&String> = turn.result.as_object().expect("envelope object").keys().collect();
    assert!(
        keys.iter().all(|k| !k.contains("ingredient")),
        "envelope must carry no ingredient list: {}",
        turn.result
    );
    assert_eq!(turn.spoken, vec!["multiply everything by 1.5.".to_string()]);
}

// spec: maths-and-conversions/semantic-oven-as-to-unit-returns-unsupported
#[tokio::test]
async fn semantic_oven_as_to_unit_is_unsupported_with_polite_template() {
    let _guard = env_guard();
    let turn = listen_turn(
        "what oven setting is one eighty please",
        Some(json!({
            "name": "convert",
            "arguments": {
                "value": 180,
                "from_unit": "celsius",
                "to_unit": "moderate_oven",
                "heard_text": "what oven setting is one eighty"
            }
        })),
    )
    .await;

    assert_eq!(turn.record["intent"]["command"], json!("convert"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["to_unit"], json!("moderate_oven"));
    assert_eq!(turn.result["state"], json!("unsupported_unit"), "{}", turn.result);
    assert_eq!(turn.spoken, vec!["I can't convert celsius to moderate_oven.".to_string()]);
    // Rationale: a semantic oven is accepted as a from_unit only.
    assert!(radiobox_orchestrator::skills::maths::convert(1.0, "moderate_oven", "celsius", None).is_ok());
}

// spec: maths-and-conversions/unknown-ingredient-returns-a-graceful-template
#[tokio::test]
async fn unknown_ingredient_polenta_speaks_no_density_template() {
    let _guard = env_guard();
    let turn = listen_turn(
        "what does a cupful of that yellow cornmeal weigh",
        Some(json!({
            "name": "convert",
            "arguments": {
                "value": 1,
                "from_unit": "cup",
                "to_unit": "g",
                "ingredient": "polenta",
                "heard_text": "how many grams in a cup of polenta"
            }
        })),
    )
    .await;

    assert_eq!(turn.record["intent"]["args"]["ingredient"], json!("polenta"), "{}", turn.record);
    assert_eq!(turn.result["state"], json!("unsupported_ingredient"), "{}", turn.result);
    assert_eq!(turn.spoken, vec!["I don't have a density for polenta.".to_string()]);
}

/// Ollama stub that records the `tools` array of every scoped maths call
/// and answers it with empty content.
async fn spawn_tools_capturing_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let tracked = seen.clone();
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    match body.get("tools") {
                        None => Json(json!({
                            "message": { "role": "assistant", "content": "maths" },
                            "done": true,
                            "done_reason": "stop"
                        })),
                        Some(tools) => {
                            tracked.lock().unwrap().push(tools.clone());
                            Json(json!({
                                "message": { "role": "assistant", "content": "" },
                                "done": true,
                                "done_reason": "stop"
                            }))
                        }
                    }
                }
            }),
        );
    (spawn_server(router).await, seen)
}

// spec: maths-and-conversions/scoped-maths-call-carries-only-maths-tools
#[tokio::test]
async fn scoped_maths_fallback_request_carries_only_calculate_and_convert_tools() {
    let _guard = env_guard();
    let (ollama, seen) = spawn_tools_capturing_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let ctx = OrchestratorContext::new(ServerState::new(test_config()).expect("state"));
    let skill = MathsSkill::new();
    let utt = Utterance::text("what is two thousand four hundred and seventeen divided by three");
    let claim = radiobox_voice::skill::Claim {
        diagnostic: None,
        stored_result: None,
        stored_resolved: None,
        model_free: false,
    };
    let _ = skill.dispatch(&ctx, &utt, claim).await;

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "exactly one scoped call: {seen:?}");
    let names: Vec<&str> = seen[0]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(names, vec!["calculate", "convert"]);
    let serialised = seen[0].to_string();
    for other in ["play_live_radio", "weather_query", "start_timer"] {
        assert!(!serialised.contains(other), "{other} leaked into {serialised}");
    }
}

// spec: maths-and-conversions/unsupported-unit-pair-returns-a-graceful-template
#[tokio::test]
async fn grams_to_ml_with_no_ingredient_is_unsupported_unit_with_polite_template() {
    let _guard = env_guard();
    let turn = listen_turn(
        "how much space does two hundred of those take up",
        Some(json!({
            "name": "convert",
            "arguments": {
                "value": 200,
                "from_unit": "g",
                "to_unit": "ml",
                "heard_text": "convert 200 grams to millilitres"
            }
        })),
    )
    .await;

    assert_eq!(turn.record["intent"]["command"], json!("convert"), "{}", turn.record);
    assert_eq!(turn.record["intent"]["args"]["from_unit"], json!("g"));
    assert_eq!(turn.record["intent"]["args"]["to_unit"], json!("ml"));
    assert!(turn.record["intent"]["args"]["ingredient"].is_null(), "{}", turn.record);
    // No mass->volume entry without an ingredient.
    assert!(radiobox_orchestrator::skills::maths::convert(200.0, "g", "ml", None).is_err());
    assert_eq!(turn.result["state"], json!("unsupported_unit"), "{}", turn.result);
    assert_eq!(turn.spoken, vec!["I can't convert g to ml.".to_string()]);
}

// spec: maths-and-conversions/volume-to-mass-with-no-ingredient-is-unsupported
#[tokio::test]
async fn cup_to_grams_with_no_ingredient_is_unsupported_and_never_assumes_water() {
    let _guard = env_guard();
    let turn = listen_turn(
        "how heavy is a single cupful",
        Some(json!({
            "name": "convert",
            "arguments": {
                "value": 1,
                "from_unit": "cup",
                "to_unit": "g",
                "heard_text": "how many grams in a cup"
            }
        })),
    )
    .await;

    assert_eq!(turn.record["intent"]["command"], json!("convert"), "{}", turn.record);
    assert!(turn.record["intent"]["args"]["ingredient"].is_null(), "{}", turn.record);
    assert_eq!(turn.result["state"], json!("unsupported_unit"), "{}", turn.result);
    assert_eq!(turn.spoken, vec!["I can't convert cup to g.".to_string()]);
    // Not water density (1 cup = 250 g): no numeric result anywhere.
    assert!(turn.result.get("result").is_none(), "{}", turn.result);
    assert!(radiobox_orchestrator::skills::maths::convert(1.0, "cup", "g", None).is_err());
    assert!(!turn.spoken[0].contains("250"));
}
