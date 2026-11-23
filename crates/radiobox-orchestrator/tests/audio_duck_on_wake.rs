//! `audio-duck-on-wake`: the listen-window duck through real voice turns.
//!
//! Each turn test runs the full wake cycle at the HTTP boundary —
//! `/listening/start` (the wake duck) then `/listen` carrying the minted
//! `listen_token` — over a stub resolver that logs every call, so the
//! end-of-listen resume policy is asserted from what reached the resolver.
//! The structural tests read the crate source: they guard that
//! listen-window state has exactly one owner.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

// --- rig ----------------------------------------------------------------

/// Resolver stub answering every route from the generated contracts and
/// logging each call as `"METHOD /path"`.
async fn spawn_logging_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let router = Router::new().fallback(move |method: Method, uri: Uri| {
        let log = l.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("{method} {path}"));
            let body = match path.as_str() {
                "/pause" => contract("state/paused"),
                "/unpause" => contract("unpause/playing"),
                "/stop" => contract("state/stopped"),
                "/play" => contract("play/live-radio"),
                "/state" => contract("state/playing-live"),
                _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            };
            (StatusCode::OK, Json(body)).into_response()
        }
    });
    (spawn_server(router).await, log)
}

fn calls_to(log: &Arc<Mutex<Vec<String>>>, call: &str) -> usize {
    log.lock().unwrap().iter().filter(|c| c.as_str() == call).count()
}

/// Answers each transcribe call with the next queued transcript (the last
/// one repeats).
struct StubAsr {
    transcripts: Mutex<Vec<&'static str>>,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        let transcript = {
            let mut q = self.transcripts.lock().unwrap();
            if q.len() > 1 { q.remove(0) } else { q[0] }
        };
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcripts: &[&'static str]) -> String {
    let transcripts = Mutex::new(transcripts.to_vec());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcripts }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

/// Pins `OLLAMA_BASE_URL` to an unreachable address for the test's life,
/// so only deterministic regex claims can route.
struct OllamaUnreachable {
    previous: Option<String>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl OllamaUnreachable {
    fn pin() -> Self {
        let guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        Self {
            previous,
            _guard: guard,
        }
    }
}

impl Drop for OllamaUnreachable {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

async fn wake_rig(
    transcripts: &[&'static str],
) -> (Arc<ServerState>, Router, Arc<Mutex<Vec<String>>>, TestServer) {
    let (resolver, log) = spawn_logging_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = spawn_asr_stub(transcripts).await;
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());
    (state, app, log, resolver)
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("parse json")
}

/// `/listening/start`: returns the minted listen token.
async fn wake(app: &Router) -> u64 {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await["result"]["listen_token"]
        .as_u64()
        .expect("listen_token")
}

/// `/listen` from the wake loop, carrying the window's `listen_token`.
async fn listen(app: &Router, token: u64) -> (StatusCode, Value) {
    let boundary = "radiobox-duck-on-wake";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nwakeword\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"listen_token\"\r\n\r\n{token}\r\n\
         --{boundary}--\r\n"
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listen")
                .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .expect("listen");
    let status = response.status();
    (status, body_json(response).await)
}

/// BBC playing, then the wake duck: intent is `ListenDucked` under `token`.
async fn duck_bbc(state: &Arc<ServerState>, app: &Router) -> u64 {
    state.conversation.note_provider_playing(Provider::Bbc).await;
    let token = wake(app).await;
    assert!(
        matches!(
            state.conversation.intent().await,
            PlaybackIntent::ListenDucked { token: t, .. } if t == token
        ),
        "precondition: the wake ducked playback"
    );
    token
}

// --- turn tests ---------------------------------------------------------

// spec: audio-duck-on-wake/no-unpause-after-explicit-stop-command
#[tokio::test]
async fn stop_turn_after_a_wake_duck_leaves_user_stopped_and_never_resumes() {
    let _ollama = OllamaUnreachable::pin();
    let (state, app, log, _resolver) = wake_rig(&["stop"]).await;
    let token = duck_bbc(&state, &app).await;

    let (status, body) = listen(&app, token).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert_eq!(body["result"]["action"], json!("stop"), "{body}");
    assert_eq!(calls_to(&log, "POST /stop"), 1, "the stop reached the resolver");
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped,
        "the Stop dispatch moved ListenDucked to UserStopped"
    );
    assert_eq!(calls_to(&log, "POST /unpause"), 0, "end-of-listen must not resume: {log:?}");
}

// spec: audio-duck-on-wake/no-unpause-after-explicit-pause-command
#[tokio::test]
async fn pause_turn_after_a_wake_duck_leaves_user_stopped_and_never_resumes() {
    let _ollama = OllamaUnreachable::pin();
    let (state, app, log, _resolver) = wake_rig(&["pause"]).await;
    let token = duck_bbc(&state, &app).await;

    let (status, body) = listen(&app, token).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert_eq!(body["result"]["action"], json!("pause"), "{body}");
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped,
        "the Pause dispatch moved ListenDucked to UserStopped"
    );
    assert_eq!(calls_to(&log, "POST /unpause"), 0, "end-of-listen must not resume: {log:?}");
}

// spec: audio-duck-on-wake/no-unpause-after-new-play-command-replaces-content
#[tokio::test]
async fn live_station_turn_after_a_wake_duck_plays_via_play_and_never_resumes() {
    let _ollama = OllamaUnreachable::pin();
    let (state, app, log, _resolver) = wake_rig(&["play radio 4"]).await;
    let token = duck_bbc(&state, &app).await;

    let (status, body) = listen(&app, token).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(calls_to(&log, "POST /play"), 1, "new content starts via /play: {log:?}");
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::Playing,
        "the play dispatch moved ListenDucked to Playing"
    );
    assert_eq!(calls_to(&log, "POST /unpause"), 0, "end-of-listen must not resume: {log:?}");
}

// spec: audio-duck-on-wake/no-unpause-after-user-stopped-then-misroute-or-transient-error
#[tokio::test]
async fn misrouted_turn_after_a_stop_finalizes_the_window_without_resuming() {
    let _ollama = OllamaUnreachable::pin();
    // Turn 1: "Jarvis, stop" while Radio 4 plays. Turn 2: an utterance no
    // skill claims, which falls to the (unreachable) aggregator and fails.
    let (state, app, log, _resolver) = wake_rig(&["stop", "frobnicate the wobbly gnome"]).await;
    let token = duck_bbc(&state, &app).await;
    let (status, body) = listen(&app, token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["action"], json!("stop"), "{body}");
    assert_eq!(state.conversation.intent().await, PlaybackIntent::UserStopped);

    let token2 = wake(&app).await;
    assert_eq!(state.conversation.current().await, Some(token2));
    assert_eq!(state.conversation.intent().await, PlaybackIntent::UserStopped);

    let (status, body) = listen(&app, token2).await;

    assert!(!status.is_success(), "the turn must fail: {status} {body}");
    assert_eq!(body["ok"], json!(false), "{body}");
    assert_eq!(
        state.conversation.current().await,
        None,
        "the error-finalization path ran end-of-listen"
    );
    assert_eq!(state.conversation.intent().await, PlaybackIntent::UserStopped);
    assert_eq!(calls_to(&log, "POST /unpause"), 0, "stopped audio stays stopped: {log:?}");
}

// --- structural guards --------------------------------------------------

fn crate_source(rel: &str) -> String {
    let path = format!("{}/src/{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

/// Code lines of `src` with `//` line comments removed.
fn code_lines(src: &str) -> Vec<String> {
    src.lines()
        .map(|l| match l.find("//") {
            Some(i) => l[..i].to_string(),
            None => l.to_string(),
        })
        .collect()
}

/// `(name, type)` for each field of `pub struct <name> { ... }` in `src`.
fn struct_fields(src: &str, name: &str) -> Vec<(String, String)> {
    let lines = code_lines(src);
    let open = format!("pub struct {name} {{");
    let start = lines
        .iter()
        .position(|l| l.trim_start().starts_with(&open))
        .unwrap_or_else(|| panic!("no `{open}`"));
    let field = regex::Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?([a-z_][a-z0-9_]*)\s*:\s*(.+?),?\s*$").unwrap();
    lines[start + 1..]
        .iter()
        .take_while(|l| l.trim() != "}")
        .filter_map(|l| field.captures(l))
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect()
}

// spec: audio-duck-on-wake/serverstate-exposes-a-single-listen-window-handle
#[test]
fn server_state_carries_one_listen_window_handle_and_no_loose_duck_state() {
    let fields = struct_fields(&crate_source("server.rs"), "ServerState");
    assert!(fields.len() > 10, "parsed ServerState fields: {fields:?}");

    let handles: Vec<_> = fields
        .iter()
        .filter(|(_, ty)| ty.contains("Conversation") || ty.contains("ListenWindow"))
        .collect();
    assert_eq!(
        handles,
        vec![&("conversation".to_string(), "Arc<Conversation>".to_string())],
        "exactly one field carries listen-window state"
    );
    for (name, _) in &fields {
        for forbidden in ["playback_intent", "current_listen_token", "listen_token_counter"] {
            assert_ne!(name, forbidden, "ServerState must not carry `{forbidden}`");
        }
        assert!(
            !name.contains("intent") && !name.contains("listen_token") && !name.contains("ducked"),
            "loose listen-window field on ServerState: `{name}`"
        );
    }

    let chime = code_lines(&crate_source("chime.rs")).join("\n");
    assert!(
        !chime.contains("ducked_for_listen"),
        "ChimeCoordinator must not expose a ducked_for_listen flag"
    );
    let coordinator = struct_fields(&crate_source("chime.rs"), "ChimeCoordinator");
    assert!(
        coordinator.iter().all(|(n, _)| !n.contains("duck")),
        "duck bookkeeping must live in the conversation module: {coordinator:?}"
    );
}
