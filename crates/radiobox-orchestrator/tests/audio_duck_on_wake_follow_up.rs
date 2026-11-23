//! `audio-duck-on-wake`: the wake duck is HELD across a follow-up window.
//!
//! Drives the real HTTP surface against one `ServerState`: `/listening/start`
//! ducks (resolver `/pause`), a `/listen` turn opens a follow-up window with a
//! spoken clarifying prompt, and the re-armed no-wake capture arrives as
//! `source=follow_up`. Every resolver request is recorded by path, so a
//! restore (`/unpause`) or a re-duck (a second `/pause`) anywhere between the
//! original turn and the follow-up capture is visible.

mod http_common;

use axum::body::to_bytes;
use axum::extract::Request as AxumRequest;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::spotify::Provider;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// ASR stub returning the scripted transcripts in order, one per call.
struct ScriptedAsr {
    script: Arc<Mutex<VecDeque<&'static str>>>,
}

#[tonic::async_trait]
impl Asr for ScriptedAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        let transcript = self
            .script
            .lock()
            .expect("script lock")
            .pop_front()
            .expect("ASR called more times than scripted");
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_scripted_asr(script: &[&'static str]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let script = Arc::new(Mutex::new(script.iter().copied().collect()));
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(ScriptedAsr { script }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

/// Resolver stub recording every request path. `/pause` and `/unpause`
/// answer with the playback-envelope contract; anything else is a 404.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let pause_paths = paths.clone();
    let unpause_paths = paths.clone();
    let other_paths = paths.clone();
    let app = Router::new()
        .route(
            "/pause",
            post(move || {
                let paths = pause_paths.clone();
                async move {
                    paths.lock().unwrap().push("/pause".to_string());
                    Json(contract("unpause/playing").with_field("state", json!("paused")))
                }
            }),
        )
        .route(
            "/unpause",
            post(move || {
                let paths = unpause_paths.clone();
                async move {
                    paths.lock().unwrap().push("/unpause".to_string());
                    Json(contract("unpause/playing"))
                }
            }),
        )
        .fallback(move |req: AxumRequest| {
            let paths = other_paths.clone();
            async move {
                paths.lock().unwrap().push(req.uri().path().to_string());
                StatusCode::NOT_FOUND
            }
        });
    (spawn_server(app).await, paths)
}

/// Ollama stub: the skill picker routes everything to `bbc` except a "cat"
/// line (picker unsure → cross-talk); bbc's scoped extraction yields no tool,
/// which is bbc's clarify-on-failure trigger. The follow-up decider says
/// `unrelated`.
async fn spawn_clarifying_ollama() -> TestServer {
    fn user_text(body: &Value) -> String {
        body["messages"]
            .as_array()
            .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string()
    }
    let reply = |content: &str| {
        Json(json!({
            "message": { "role": "assistant", "content": content },
            "done": true,
            "done_reason": "stop"
        }))
    };
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| async move {
                if body.get("tools").is_some() {
                    return reply("I'm not sure what you mean.");
                }
                let raw = body.to_string();
                if raw.contains("unrelated — the reply is none of the above") {
                    reply("unrelated")
                } else if user_text(&body).to_lowercase().contains("cat") {
                    reply("not_a_skill")
                } else {
                    reply("bbc")
                }
            }),
        );
    spawn_server(app).await
}

struct OllamaEnv(Option<String>);

impl Drop for OllamaEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

async fn listen(state: &Arc<ServerState>, source: &str) -> Value {
    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-duck-hold",
            "RIFFfakeWAVE",
            Some(source),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    serde_json::from_slice(&body).expect("json")
}

fn count(paths: &Arc<Mutex<Vec<String>>>, path: &str) -> usize {
    paths.lock().unwrap().iter().filter(|p| p.as_str() == path).count()
}

/// WHEN a wake ducks playback and the turn opens a follow-up window, THEN
/// playback stays ducked (listen token held, intent `ListenDucked`, no
/// `/unpause`) through the spoken clarifying prompt AND through the re-armed
/// no-wake capture, AND there is no restore-then-re-duck bump: exactly one
/// `/pause` and zero `/unpause` reach the resolver across the whole sequence.
// spec: audio-duck-on-wake/duck-is-held-across-the-prompt-and-the-follow-up-capture
#[tokio::test]
async fn duck_is_held_across_the_clarifying_prompt_and_the_follow_up_capture() {
    let _guard = env_guard();
    let ollama = spawn_clarifying_ollama().await;
    let _ollama_env = OllamaEnv(std::env::var("OLLAMA_BASE_URL").ok());
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let (resolver, paths) = spawn_recording_resolver().await;
    let (piper, spoken) = spawn_piper_capturing_text().await;

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_scripted_asr(&[
        "hey jarvis, find me something nice to hear",
        "did you remember to feed the cat",
    ])
    .await;
    cfg.skill_picker_enabled = true;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    state.conversation.note_provider_playing(Provider::Bbc).await;

    // The wake ducks playback.
    let start = router(state.clone())
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .expect("listening/start");
    assert_eq!(start.status(), StatusCode::OK);
    let token = state.conversation.current().await.expect("listen token");
    assert_eq!(count(&paths, "/pause"), 1, "the wake ducks once");

    // The original turn opens a follow-up window with a spoken prompt.
    let first = listen(&state, "wakeword").await;
    assert_eq!(
        first["result"]["expecting_followup"],
        json!(true),
        "body: {first}"
    );
    let prompts = spoken.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(
        prompts
            .iter()
            .any(|t| t.contains("What would you like to play?")),
        "the clarifying prompt is spoken: {prompts:?}"
    );
    assert!(state.conversation.is_awaiting_follow_up().await);
    assert_eq!(
        state.conversation.current().await,
        Some(token),
        "the listen window (and its duck) is held through the prompt"
    );
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    assert_eq!(count(&paths, "/unpause"), 0, "no restore after the prompt");

    // The re-armed no-wake capture arrives; the window stays open.
    let second = listen(&state, "follow_up").await;
    assert_eq!(
        second["result"]["follow_up"],
        json!("discarded"),
        "body: {second}"
    );
    assert_eq!(second["result"]["expecting_followup"], json!(true));
    assert_eq!(
        state.conversation.current().await,
        Some(token),
        "the duck is still held through the re-armed capture"
    );
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    // No restore-then-re-duck bump anywhere in the sequence.
    assert_eq!(count(&paths, "/unpause"), 0, "never restored: {paths:?}");
    assert_eq!(count(&paths, "/pause"), 1, "never re-ducked: {paths:?}");
}
