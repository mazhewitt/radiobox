//! `speech-understanding` text-only contract on the scoped-skill path:
//! `TimerSkill::dispatch` (no stored regex claim, so the scoped LLM call
//! runs) POSTs the post-ASR transcript to Ollama's native `/api/chat` as a
//! plain JSON string, with no `input_audio` part.

mod http_common;

use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::timer::TimerSkill;
use radiobox_orchestrator::skills::OrchestratorContext;
use radiobox_voice::skill::{Claim, Skill, Utterance};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const TRANSCRIPT: &str = "set a 12 second timer";

// spec: speech-understanding/scoped-skill-dispatch-sends-a-text-only-chat-message
#[tokio::test]
async fn scoped_timer_dispatch_posts_transcript_as_text_only_chat() {
    let _guard = env_guard();
    let bodies: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let ollama = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(("/api/chat".to_string(), body));
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "function": {
                                "name": "start_timer",
                                "arguments": {
                                    "duration_secs": 12,
                                    "heard_text": TRANSCRIPT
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
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let mut cfg = test_config();
    cfg.dry_run = true;
    let ctx = OrchestratorContext::new(ServerState::new(cfg).expect("state"));
    let _ = TimerSkill::new()
        .dispatch(&ctx, &Utterance::text(TRANSCRIPT), Claim::empty())
        .await;

    let recorded = bodies.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1, "exactly one scoped chat: {recorded:?}");
    let (route, body) = &recorded[0];
    assert_eq!(route, "/api/chat");
    assert_eq!(
        body["messages"][1]["content"],
        Value::String(TRANSCRIPT.to_string()),
        "{body}"
    );
    assert!(
        !body.to_string().contains("input_audio"),
        "audio part sent: {body}"
    );
}
