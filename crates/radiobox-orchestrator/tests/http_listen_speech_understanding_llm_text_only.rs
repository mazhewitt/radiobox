//! `speech-understanding` ASR-first dispatch: a transcript no skill regex
//! claims falls through to the aggregator LLM with text only, and the
//! dispatched result is enveloped exactly like a regex-matched turn. Driven
//! through the real `/listen` handler with an in-process tonic ASR stub and
//! an Ollama stub that records every `/api/chat` body.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const DRIVE_HOME: &str = "find me something funny on radio 4 for the drive home";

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

/// Ollama stub that records every `/api/chat` body and answers each with a
/// `play_live_radio` tool call for Radio 4.
async fn spawn_recording_tool_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(body);
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "function": {
                                "name": "play_live_radio",
                                "arguments": {
                                    "station": "bbc_radio_fourfm",
                                    "heard_text": DRIVE_HOME
                                }
                            }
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

async fn listen(transcript: &'static str) -> (Value, Vec<Value>) {
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, bodies) = spawn_recording_tool_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.dry_run = true;
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-llm-text-only",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body");
    let body: Value = serde_json::from_slice(&bytes).expect("listen JSON");

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    let recorded = bodies.lock().unwrap().clone();
    (body, recorded)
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

fn sorted_keys(v: &Value) -> Vec<String> {
    let mut keys: Vec<String> = v
        .as_object()
        .unwrap_or_else(|| panic!("expected object: {v}"))
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

// spec: speech-understanding/asr-transcript-does-not-match-the-regex-gemma-is-invoked-with-text-only
#[tokio::test]
async fn unmatched_transcript_falls_through_to_aggregator_with_text_only() {
    let _guard = env_guard();

    let (fallthrough, llm_bodies) = listen(DRIVE_HOME).await;

    // Fell through to the aggregator: the last chat carries the full
    // aggregated tool set (not a 1–3 tool scoped call).
    let aggregator = llm_bodies
        .last()
        .unwrap_or_else(|| panic!("LLM never invoked: {fallthrough}"));
    let names = tool_names(aggregator);
    assert!(names.len() > 3, "aggregator tool set expected: {names:?}");
    assert!(names.iter().any(|n| n == "play_live_radio"), "{names:?}");

    // Every chat body sends the transcript as a JSON string user content,
    // and no message carries an `input_audio` part (or any audio at all).
    for body in &llm_bodies {
        let users: Vec<&Value> = body["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .filter(|m| m["role"] == "user")
            .collect();
        assert_eq!(users.len(), 1, "{body}");
        assert_eq!(users[0]["content"], Value::String(DRIVE_HOME.to_string()));
        let raw = body.to_string();
        assert!(!raw.contains("input_audio"), "audio part sent: {raw}");
        for m in body["messages"].as_array().unwrap() {
            assert!(m["content"].is_string(), "non-text content: {m}");
            assert!(m.get("images").is_none(), "media attached: {m}");
        }
    }

    // Dispatched whatever tool the LLM returned.
    assert_eq!(fallthrough["tool"], "play_live_radio", "{fallthrough}");
    assert_eq!(
        fallthrough["result"]["station_id"], "bbc_radio_fourfm",
        "{fallthrough}"
    );

    // Envelope shaped identically to the regex-matched path.
    let (regex_matched, regex_llm) = listen("play radio four").await;
    assert!(regex_llm.is_empty(), "regex path must skip the LLM");
    assert_eq!(regex_matched["tool"], "play_live_radio", "{regex_matched}");
    assert_eq!(sorted_keys(&fallthrough), sorted_keys(&regex_matched));
    assert_eq!(
        sorted_keys(&fallthrough["result"]),
        sorted_keys(&regex_matched["result"])
    );
    assert_eq!(
        regex_matched["result"]["station_id"],
        fallthrough["result"]["station_id"]
    );
}
