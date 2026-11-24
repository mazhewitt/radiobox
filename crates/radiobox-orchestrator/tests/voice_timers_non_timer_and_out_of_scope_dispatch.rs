//! voice-timers: utterances that are not timer commands never reach a timer
//! tool. "play Radio 4" is claimed by the BBC closed-vocab station regex with
//! no LLM call and dispatched as a live station; a phrasing outside the
//! closed vocabulary that Gemma resolves to `play_live_radio` dispatches the
//! same live station. "book me a taxi" gets no tool call from Gemma (whose
//! prompt carries no out-of-scope refusal rule) and takes the no-tool-call
//! fall-through: the teaching backstop on a confident wake, silence on a
//! low-confidence one.

mod http_common;

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TIMER_TOOLS: [&str; 7] = [
    "start_timer",
    "cancel_timer",
    "pause_timer",
    "resume_timer",
    "extend_timer",
    "query_timer",
    "stop_everything",
];

/// Ollama stub that records every `/api/chat` body and answers with
/// `message` (a tool call or empty prose).
async fn spawn_recording_ollama(message: Value) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let (seen, message) = (seen.clone(), message.clone());
            async move {
                seen.lock().unwrap().push(body);
                Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
            }
        }),
    ))
    .await;
    (server, bodies)
}

/// Resolver expecting exactly one live-station `/play` for Radio 4.
async fn radio_4_resolver() -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .and(body_partial_json(
            json!({ "kind": "live_radio", "name": "bbc_radio_fourfm" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .expect(1)
        .mount(&resolver)
        .await;
    resolver
}

async fn say_with_resolver(resolver: &MockServer, text: &str) -> (StatusCode, Value, Arc<ServerState>) {
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.uri();
    cfg.satellite_url = sat.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let (status, body) = post_say_text(router(state.clone()), text).await;
    (status, body, state)
}

fn assert_no_timer_tool(body: &Value) {
    let tool = body["tool"].as_str().unwrap_or_default();
    assert!(!TIMER_TOOLS.contains(&tool), "a timer tool was selected: {body}");
}

// spec: voice-timers/non-timer-utterance-dispatches-as-today
#[tokio::test]
async fn play_radio_4_is_regex_claimed_and_dispatched_as_live_station_without_llm() {
    let _guard = env_guard();
    let (ollama, chats) = spawn_recording_ollama(json!({ "role": "assistant", "content": "" })).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let resolver = radio_4_resolver().await;

    let (status, body, state) = say_with_resolver(&resolver, "play Radio 4").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(chats.lock().unwrap().is_empty(), "the closed-vocab claim needs no LLM call");
    assert_eq!(body["tool"], json!("play_live_radio"), "{body}");
    assert_no_timer_tool(&body);
    assert!(state.timer_service.snapshot().is_empty(), "no timer touched");
    // `.expect(1)`: the live-station dispatch POSTed /play for Radio 4.
    resolver.verify().await;
}

// spec: voice-timers/non-timer-utterance-dispatches-as-today
#[tokio::test]
async fn gemma_play_live_radio_fallthrough_dispatches_the_same_live_station() {
    const UTTERANCE: &str = "something talky for the kitchen please";
    let _guard = env_guard();
    let (ollama, chats) = spawn_recording_ollama(json!({
        "role": "assistant",
        "tool_calls": [{
            "function": {
                "name": "play_live_radio",
                "arguments": { "station": "radio 4", "heard_text": UTTERANCE }
            }
        }]
    }))
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let resolver = radio_4_resolver().await;

    let (status, body, _state) = say_with_resolver(&resolver, UTTERANCE).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!chats.lock().unwrap().is_empty(), "the phrase must reach Gemma");
    assert_eq!(body["tool"], json!("play_live_radio"), "{body}");
    assert_no_timer_tool(&body);
    resolver.verify().await;
}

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
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

/// Drive "hey jarvis book me a taxi" through `/listen` at `wake_confidence`
/// and return (listen body, LLM bodies, Piper texts, timers left).
async fn book_a_taxi(wake_confidence: &str) -> (Value, Vec<Value>, Vec<String>, usize) {
    let (ollama, chats) = spawn_recording_ollama(json!({ "role": "assistant", "content": "" })).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let (resolver, _resolver_calls) = spawn_unpause_tracking_resolver().await;

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.no_route_wake_confidence = 0.80;
    cfg.asr_url = spawn_asr_stub("hey jarvis book me a taxi").await;
    let state = ServerState::new(cfg).expect("server state");

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-out-of-scope",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some(wake_confidence),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body");
    let body: Value = serde_json::from_slice(&bytes).expect("listen JSON");
    let chats = chats.lock().unwrap().clone();
    let texts = piper_texts.lock().unwrap().clone();
    (body, chats, texts, state.timer_service.snapshot().len())
}

fn assert_no_tool_call_turn(body: &Value, chats: &[Value], timers: usize) {
    // No closed-vocab skill claimed it: the turn reached Gemma, which
    // answered with no tool call, so no timer tool was selected.
    assert!(!chats.is_empty(), "the aggregator must have been asked: {body}");
    assert_no_timer_tool(body);
    assert_eq!(timers, 0, "no timer was started");
    // The system prompt carries no out-of-scope refusal rule: neither the
    // rule removed in the per-skill prompt diet ("For requests clearly
    // outside the supported tools ..., refuse in one short sentence and do
    // NOT call any tool.") nor any other phrasing of one.
    const REFUSAL_RULES: [&str; 5] = [
        "outside the supported tools",
        "refuse in one short sentence",
        "out of scope",
        "out-of-scope",
        "decline",
    ];
    for chat in chats {
        for m in chat["messages"].as_array().cloned().unwrap_or_default() {
            if m["role"] != "system" {
                continue;
            }
            let prompt = m["content"].as_str().unwrap_or_default().to_lowercase();
            for rule in REFUSAL_RULES {
                assert!(!prompt.contains(rule), "system prompt carries {rule:?}: {prompt}");
            }
        }
    }
}

// spec: voice-timers/out-of-scope-utterance-takes-the-no-tool-call-path
#[tokio::test]
async fn book_a_taxi_on_a_confident_wake_gets_no_tool_call_and_the_teaching_backstop() {
    let _guard = env_guard();
    let (body, chats, spoken, timers) = book_a_taxi("0.92").await;
    assert_no_tool_call_turn(&body, &chats, timers);
    assert_eq!(
        spoken,
        [radiobox_common::help_topics::no_route_teaching()],
        "the capability-teaching backstop is spoken once: {body}"
    );
}

// spec: voice-timers/out-of-scope-utterance-takes-the-no-tool-call-path
#[tokio::test]
async fn book_a_taxi_on_a_low_confidence_wake_gets_no_tool_call_and_silence() {
    let _guard = env_guard();
    let (body, chats, spoken, timers) = book_a_taxi("0.50").await;
    assert_no_tool_call_turn(&body, &chats, timers);
    assert!(spoken.is_empty(), "a low-confidence wake stays silent: {spoken:?}");
}
