//! `speech-understanding` aggregator fallthrough, driven through the real
//! `/listen` handler with an in-process tonic ASR stub and an Ollama stub
//! that records every `/api/chat` body:
//!
//! - the aggregator chat is text-only even though the turn's WAV bytes are
//!   in memory (no audio part, no base64 of the WAV in the body);
//! - Gemma misrouting the transcript "set a timer for 10 minutes" to
//!   `play_audio(name=...)` dispatches as play_audio: no timer is started
//!   by any fallback.

mod http_common;

use axum::body::to_bytes;
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{
    BbcSkill, LlmAggregate, LlmFallthroughSkill, OrchestratorContext, TimerSkill,
};
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// Not claimed by any skill regex, so the turn reaches the aggregator.
const UNCLAIMED: &str = "find me something funny on radio 4 for the drive home";
const TIMER_SHAPED: &str = "set a timer for 10 minutes";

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

/// Ollama stub that records every `/api/chat` body and answers each with
/// the given tool call.
async fn spawn_recording_ollama(
    tool: &'static str,
    arguments: Value,
) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let seen = seen.clone();
            let arguments = arguments.clone();
            async move {
                seen.lock().unwrap().push(body);
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "function": { "name": tool, "arguments": arguments }
                        }]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    ))
    .await;
    (server, bodies)
}

struct Turn {
    body: Value,
    llm_bodies: Vec<Value>,
    _timer_dir: tempfile::TempDir,
}

async fn listen(
    transcript: &'static str,
    wav: &[u8],
    tool: &'static str,
    arguments: Value,
) -> Turn {
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, bodies) = spawn_recording_ollama(tool, arguments).await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let timer_dir = tempfile::tempdir().expect("timer dir");
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.dry_run = true;
    cfg.timer_state_path = timer_dir.path().join("timers.json");
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);
    let response = app
        .oneshot(multipart_listen_request_bytes(
            "rb-aggregator-text-only",
            wav,
            Some("wakeword"),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body");
    let body: Value = serde_json::from_slice(&bytes).expect("listen JSON");

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    let llm_bodies = bodies.lock().unwrap().clone();
    Turn {
        body,
        llm_bodies,
        _timer_dir: timer_dir,
    }
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect()
}

/// The aggregator chat is the one carrying the full tool set (scoped calls
/// carry 1–3 tools).
fn aggregator_body(turn: &Turn) -> &Value {
    turn.llm_bodies
        .iter()
        .find(|b| tool_names(b).len() > 3)
        .unwrap_or_else(|| panic!("aggregator never invoked: {}", turn.body))
}

// spec: speech-understanding/aggregator-llm-fallthrough-sends-a-text-only-chat-message
#[tokio::test]
async fn aggregator_fallthrough_chat_is_text_only_with_wav_in_memory() {
    let _guard = env_guard();
    // A real-shaped WAV with a distinctive, non-silent payload so its base64
    // (or raw bytes) would be recognisable in the outbound body.
    let mut wav = pcm16k_wav(4044);
    for (i, b) in wav.iter_mut().skip(44).enumerate() {
        *b = (i * 37 % 251) as u8;
    }

    let turn = listen(
        UNCLAIMED,
        &wav,
        "play_live_radio",
        json!({ "station": "bbc_radio_fourfm", "heard_text": UNCLAIMED }),
    )
    .await;
    let aggregator = aggregator_body(&turn);

    // `content` serialises as a JSON string on every message, the user
    // message is the transcript, and there is no audio part.
    let messages = aggregator["messages"].as_array().expect("messages");
    for m in messages {
        assert!(m["content"].is_string(), "non-string content: {m}");
        assert!(m.get("images").is_none(), "media attached: {m}");
    }
    let user = messages
        .iter()
        .find(|m| m["role"] == "user")
        .expect("user message");
    assert_eq!(user["content"], Value::String(UNCLAIMED.to_string()));
    let raw = aggregator.to_string();
    assert!(!raw.contains("input_audio"), "audio part sent: {raw}");

    // The WAV bytes are not base64-encoded into the body (any slice of the
    // encoded payload, not just the whole thing).
    let b64 = base64::engine::general_purpose::STANDARD.encode(&wav);
    assert!(!raw.contains(&b64[..64]), "WAV header base64 in body");
    assert!(!raw.contains(&b64[200..264]), "WAV payload base64 in body");
    assert!(!raw.contains("UklGR"), "RIFF base64 in body: {raw}");

    assert_eq!(turn.body["tool"], "play_live_radio", "{}", turn.body);
}

/// Drives the aggregator skill itself with the timer phrase as the
/// transcript: through `/listen` the timer regex would claim it first.
#[tokio::test]
async fn misrouted_timer_as_play_audio_dispatches_play_audio_without_timer_fallback() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, bodies) = spawn_recording_ollama(
        "play_audio",
        json!({ "name": TIMER_SHAPED, "heard_text": TIMER_SHAPED }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let timer_dir = tempfile::tempdir().expect("timer dir");
    let mut cfg = test_config();
    cfg.dry_run = true;
    cfg.timer_state_path = timer_dir.path().join("timers.json");
    let state = ServerState::new(cfg).expect("server state");
    let ctx = OrchestratorContext::new(state.clone());
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> =
        vec![Box::new(BbcSkill::new()), Box::new(TimerSkill::new())];
    let fallthrough = LlmFallthroughSkill::new(LlmAggregate::from_skills(&skills));

    let outcome = fallthrough
        .try_dispatch(&ctx, &Utterance::text(TIMER_SHAPED))
        .await
        .expect("fallthrough always answers");

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    let llm_bodies = bodies.lock().unwrap().clone();

    // Gemma saw the timer phrase and had the timer tool on offer, and the
    // aggregator was the only LLM call (no scoped timer re-check).
    assert_eq!(llm_bodies.len(), 1, "LLM calls: {llm_bodies:?}");
    let aggregator = &llm_bodies[0];
    assert!(
        tool_names(aggregator).iter().any(|n| n == "start_timer"),
        "aggregator offered the timer tool"
    );
    let user = aggregator["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .find(|m| m["role"] == "user")
        .expect("user message")
        .clone();
    assert_eq!(user["content"], Value::String(TIMER_SHAPED.to_string()));

    // Dispatched per the play_audio handler, not rerouted to a timer.
    let outcome = outcome.unwrap_or_else(|f| panic!("dispatch failed: {f:?}"));
    assert_eq!(outcome.tool.as_deref(), Some("play_audio"), "{outcome:?}");
    assert_ne!(
        outcome.attributed_skill.as_deref(),
        Some("timer"),
        "{outcome:?}"
    );

    // No timer-fallback wiring fired: no timer exists.
    assert!(
        state.timer_service.snapshot().is_empty(),
        "timer started: {:?}",
        state.timer_service.snapshot()
    );
}
