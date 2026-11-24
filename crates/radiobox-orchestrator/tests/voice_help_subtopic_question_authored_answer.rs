//! `voice-help`: a topic + subtopic question ("how do I set multiple
//! timers?") reaches the `help` tool through the aggregator, which selects
//! `help(topic: "timers", subtopic: "multiple")`; the orchestrator speaks
//! the authored `timers/multiple` text verbatim through the confirmation
//! dispatch seam, with no resolver call and no second LLM call.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::{StatusCode, Uri};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const UTTERANCE: &str = "how do I set multiple timers?";

/// Ollama stub: records every `/api/chat` body. A tools-bearing call that
/// advertises `help` and carries the utterance gets the
/// `help(timers, multiple)` tool call; anything else gets empty content.
async fn spawn_help_ollama_stub() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen_clone.clone();
                async move {
                    seen.lock().expect("seen lock").push(body.clone());
                    let advertises_help = body["tools"]
                        .as_array()
                        .map(|a| a.iter().any(|t| t["function"]["name"] == "help"))
                        .unwrap_or(false);
                    let carries_utterance = body["messages"]
                        .as_array()
                        .map(|a| {
                            a.iter().any(|m| {
                                m["content"].as_str().is_some_and(|c| c.contains(UTTERANCE))
                            })
                        })
                        .unwrap_or(false);
                    if advertises_help && carries_utterance {
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "function": {
                                        "name": "help",
                                        "arguments": {
                                            "topic": "timers",
                                            "subtopic": "multiple",
                                            "heard_text": UTTERANCE
                                        }
                                    }
                                }]
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    } else {
                        Json(json!({
                            "message": { "role": "assistant", "content": "" },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    }
                }
            }),
        );
    (spawn_server(router).await, seen)
}

/// Piper stub: records the text of every `/speak` request.
async fn spawn_recording_piper() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let spoken = Arc::new(Mutex::new(Vec::new()));
    let spoken_clone = spoken.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let spoken = spoken_clone.clone();
            async move {
                if let Some(text) = body["text"].as_str() {
                    spoken.lock().expect("piper lock").push(text.to_string());
                }
                Json(json!({
                    "success": true,
                    "duration_ms": 1234,
                    "audio_out": "default",
                    "voice": "en_GB-test",
                    "chars": 64,
                }))
            }
        }),
    );
    (spawn_server(router).await, spoken)
}

/// Resolver stub that records every request path and answers 200 `{}`.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    let router = Router::new().fallback(move |uri: Uri| {
        let seen = seen_clone.clone();
        async move {
            seen.lock().expect("resolver lock").push(uri.path().to_string());
            (StatusCode::OK, Json(json!({})))
        }
    });
    (spawn_server(router).await, seen)
}

// spec: voice-help/topic-subtopic-question-gets-the-authored-subtopic-answer
#[tokio::test]
async fn multiple_timers_question_speaks_authored_timers_multiple_text_verbatim() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, chat_calls) = spawn_help_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let (resolver, resolver_calls) = spawn_recording_resolver().await;

    let (piper, piper_calls) = spawn_recording_piper().await;

    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.resolver_url = resolver.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let (status, body) = post_say_text(router(state), UTTERANCE).await;

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    let authored = radiobox_common::help_topics::TIMERS
        .subtopic("multiple")
        .expect("authored timers/multiple subtopic")
        .spoken;

    // THEN the aggregator selected help(timers, multiple) and it dispatched.
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "body: {body}");
    assert_eq!(body["tool"], Value::String("help".into()), "body: {body}");
    assert_eq!(body["result"]["topic"], "timers", "body: {body}");
    assert_eq!(body["result"]["subtopic"], "multiple", "body: {body}");
    // AND the authored timers/multiple text is spoken verbatim.
    assert_eq!(
        body["result"]["spoken"],
        Value::String(authored.to_string()),
        "body: {body}"
    );
    // ...through the confirmation dispatch seam: the confirmation is
    // spoken via Piper, verbatim, exactly once.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if !piper_calls.lock().expect("piper lock").is_empty() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "Piper never spoke the confirmation");
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        piper_calls.lock().expect("piper lock").clone(),
        vec![authored.to_string()],
        "spoken confirmation must be the authored timers/multiple text"
    );
    // AND exactly one LLM call (the aggregator's), no second call.
    let chats = chat_calls.lock().expect("seen lock");
    assert_eq!(chats.len(), 1, "exactly one LLM call: {chats:?}");
    assert!(chats[0].get("tools").is_some(), "the one call is the tool-selection call");
    // AND no resolver call.
    let paths = resolver_calls.lock().expect("resolver lock");
    assert!(paths.is_empty(), "no resolver call expected, got {paths:?}");
}
