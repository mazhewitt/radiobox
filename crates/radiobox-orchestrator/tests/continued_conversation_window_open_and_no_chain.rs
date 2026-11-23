//! `continued-conversation`: the no-wake follow-up window, driven end to end
//! through the real HTTP surface against one `ServerState`.
//!
//! A wake ducks playback (`/listening/start` → resolver `/pause`), the wake
//! turn fails recoverably in bbc (its scoped extraction yields no tool) and
//! bbc's clarify outcome opens the window. What happens next is the subject
//! of each test: the window itself, and a follow-up reply that fails the
//! same way again (one hop only, no second window).

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::conversation::{ClarificationKind, Phase};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const BBC_PROMPT: &str = "I didn't find that BBC content. What would you like to play?";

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

/// Resolver stub: `/pause` and `/unpause` (the duck and its restore) answer
/// with the playback-envelope contract; anything else is a 404.
async fn spawn_ducking_resolver() -> TestServer {
    let app = Router::new()
        .route(
            "/pause",
            post(|| async {
                Json(contract("unpause/playing").with_field("state", json!("paused")))
            }),
        )
        .route(
            "/unpause",
            post(|| async { Json(contract("unpause/playing")) }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND });
    spawn_server(app).await
}

/// Ollama stub: the skill picker routes everything to `bbc`; bbc's scoped
/// extraction yields no tool (bbc's clarify-on-failure trigger). The
/// follow-up decider says `unrelated`.
async fn spawn_clarifying_ollama() -> TestServer {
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
                if body
                    .to_string()
                    .contains("unrelated — the reply is none of the above")
                {
                    reply("unrelated")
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

struct Rig {
    state: Arc<ServerState>,
    spoken: Arc<Mutex<Vec<String>>>,
    _resolver: TestServer,
    _piper: TestServer,
    _ollama: TestServer,
    _ollama_env: OllamaEnv,
}

impl Rig {
    fn spoken(&self) -> Vec<String> {
        self.spoken.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Playback is active (BBC), the wake ducks it, and the wake turn's
/// transcript is the first scripted line; later lines answer follow-ups.
async fn ducked_rig(script: &[&'static str]) -> Rig {
    let ollama = spawn_clarifying_ollama().await;
    let ollama_env = OllamaEnv(std::env::var("OLLAMA_BASE_URL").ok());
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let resolver = spawn_ducking_resolver().await;
    let (piper, spoken) = spawn_piper_capturing_text().await;

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_scripted_asr(script).await;
    cfg.skill_picker_enabled = true;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    state.conversation.note_provider_playing(Provider::Bbc).await;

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
    Rig {
        state,
        spoken,
        _resolver: resolver,
        _piper: piper,
        _ollama: ollama,
        _ollama_env: ollama_env,
    }
}

async fn listen(state: &Arc<ServerState>, source: &str) -> Value {
    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-cc-window",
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

/// WHEN a turn fails recoverably and bbc requests a follow-up window, THEN
/// its clarifying prompt is spoken, AND the satellite is told to open a
/// no-wake capture (`expecting_followup`), AND the conversation is
/// `AwaitingFollowUp` with that clarification recorded as pending.
// spec: continued-conversation/a-recoverable-failure-opens-one-no-wake-window
#[tokio::test]
async fn a_recoverable_bbc_failure_speaks_its_prompt_and_awaits_a_no_wake_reply() {
    let _guard = env_guard();
    let rig = ducked_rig(&["hey jarvis, find me something nice to hear"]).await;

    let body = listen(&rig.state, "wakeword").await;

    assert_eq!(rig.spoken(), vec![BBC_PROMPT.to_string()], "body: {body}");
    assert_eq!(
        body["result"]["expecting_followup"],
        json!(true),
        "the satellite re-arms a no-wake capture: {body}"
    );
    assert!(matches!(
        rig.state.conversation.phase().await,
        Phase::AwaitingFollowUp
    ));
    let pending = rig
        .state
        .conversation
        .pending()
        .await
        .expect("the clarification is recorded as pending");
    assert_eq!(pending.skill, "bbc");
    assert_eq!(pending.kind, ClarificationKind::RepeatThat);
    assert_eq!(pending.prompt_spoken, BBC_PROMPT);
}

/// WHEN a follow-up reply runs as a turn whose outcome, on the original
/// turn, opened a window (the same recoverable bbc failure), THEN no second
/// window opens AND the system returns to wake-listening: no
/// `expecting_followup`, phase `Idle`, the listen window ended.
// spec: continued-conversation/a-follow-up-turn-does-not-chain-a-second-window
#[tokio::test]
async fn a_follow_up_turn_that_would_offer_a_window_does_not_open_another() {
    let _guard = env_guard();
    let rig = ducked_rig(&[
        "hey jarvis, find me something nice to hear",
        "find me something nice to hear",
    ])
    .await;
    let first = listen(&rig.state, "wakeword").await;
    assert_eq!(
        first["result"]["expecting_followup"],
        json!(true),
        "on the original turn this outcome offers a window: {first}"
    );

    let body = listen(&rig.state, "follow_up").await;

    assert_ne!(body["result"]["follow_up"], json!("discarded"), "body: {body}");
    assert_ne!(
        body["result"]["expecting_followup"],
        json!(true),
        "no re-armed capture: {body}"
    );
    assert!(!rig.state.conversation.is_awaiting_follow_up().await);
    assert!(matches!(rig.state.conversation.phase().await, Phase::Idle));
    assert_eq!(
        rig.state.conversation.current().await,
        None,
        "back to wake-listening: {body}"
    );
    assert_eq!(
        rig.spoken().iter().filter(|t| t.as_str() == BBC_PROMPT).count(),
        1,
        "the clarifying prompt is not asked a second time: {:?}",
        rig.spoken()
    );
}
