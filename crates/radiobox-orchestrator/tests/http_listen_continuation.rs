//! `/listen` end-to-end coverage for the continuation window
//! (`.scratch/satellite-post-wake-endpointing/02`, option C).
//!
//! A transcript whisper ended with its truncation marker ("put eggs on
//! the...") and no deterministic pre-claim matched is NOT routed: the
//! orchestrator boops, holds the prefix, and opens a follow-up window; the
//! next capture is joined to the prefix and routed through the FULL router
//! (never the follow-up decider). Each test drives real `/listen` calls
//! against one `ServerState`, with a scripted ASR stub returning one
//! transcript per call.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::conversation::ClarificationKind;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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

/// Ollama stub that counts every `/api/chat` call (decider, picker,
/// aggregator alike) and answers with prose (no tool call).
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let tracked = calls.clone();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let tracked = tracked.clone();
                async move {
                    tracked.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "message": { "role": "assistant", "content": "unrelated" },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(app).await, calls)
}

struct Harness {
    state: Arc<ServerState>,
    bridge_calls: Arc<Mutex<Vec<Value>>>,
    satellite: Arc<Mutex<SatelliteCannedCalls>>,
    ollama_calls: Arc<AtomicUsize>,
    _servers: Vec<TestServer>,
    previous_ollama: Option<String>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        match self.previous_ollama.take() {
            Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

async fn harness(script: &[&'static str]) -> Harness {
    harness_with(script, None).await
}

async fn harness_with(script: &[&'static str], activations: Option<&std::path::Path>) -> Harness {
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
    let (satellite_srv, satellite) = spawn_canned_satellite().await;
    let mut cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
    cfg.satellite_url = satellite_srv.base_url.clone();
    cfg.dry_run = false; // the satellite client is gated on dry_run
    cfg.asr_url = spawn_scripted_asr(script).await;
    if let Some(dir) = activations {
        cfg.activations_enabled = true;
        cfg.activations_dir = dir.to_path_buf();
    }
    let state = ServerState::new(cfg).expect("server state");
    Harness {
        state,
        bridge_calls,
        satellite,
        ollama_calls,
        _servers: vec![ollama, bridge, satellite_srv],
        previous_ollama,
    }
}

async fn listen(state: &Arc<ServerState>, source: &str) -> Value {
    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-cont",
            "RIFFfakeWAVE",
            Some(source),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    serde_json::from_slice(&body).expect("json")
}

fn boops(h: &Harness) -> usize {
    h.satellite
        .lock()
        .expect("satellite calls")
        .play_canned
        .iter()
        .filter(|id| id.as_str() == "boop")
        .count()
}

/// Assert the first capture opened a continuation window: no tts (the
/// satellite boops for a tts-less arm), `expecting_followup`, prefix held as
/// a `Continuation` pending.
async fn assert_continuation_opened(h: &Harness, body: &Value, prefix: &str) {
    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(
        body["result"]["expecting_followup"],
        json!(true),
        "body: {body}"
    );
    assert!(
        body["result"].get("tts").is_none(),
        "no spoken prompt: {body}"
    );
    assert_eq!(
        boops(h),
        0,
        "the satellite plays the boop (tts-less arm), not the orchestrator"
    );
    let pending = h.state.conversation.pending().await.expect("pending held");
    assert_eq!(pending.kind, ClarificationKind::Continuation);
    assert_eq!(pending.original_query, prefix);
}

#[tokio::test]
async fn truncated_command_then_rest_routes_the_joined_text_to_shopping_list() {
    let _guard = env_guard();
    let h = harness(&["jarvis, put eggs on the...", "shopping list."]).await;

    let first = listen(&h.state, "wakeword").await;
    assert_continuation_opened(&h, &first, "put eggs on the").await;
    assert!(
        h.bridge_calls.lock().unwrap().is_empty(),
        "prefix not routed"
    );

    let second = listen(&h.state, "follow_up").await;
    assert_eq!(
        second["tool"],
        json!("add_to_shopping_list"),
        "body: {second}"
    );
    let calls = h.bridge_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["message"], json!("eggs"));
    assert_eq!(
        h.ollama_calls.load(Ordering::SeqCst),
        0,
        "the join must never go through the follow-up decider (or any LLM)"
    );
    assert!(
        h.state.conversation.pending().await.is_none(),
        "prefix consumed"
    );
}

#[tokio::test]
async fn unicode_ellipsis_opens_a_continuation_too() {
    let _guard = env_guard();
    let h = harness(&["hi jarvis, put tinned tomatoes and non-alcoholic fizz on the…"]).await;
    let first = listen(&h.state, "wakeword").await;
    assert_continuation_opened(
        &h,
        &first,
        "put tinned tomatoes and non-alcoholic fizz on the",
    )
    .await;
}

#[tokio::test]
async fn bare_play_with_ellipsis_opens_a_continuation() {
    let _guard = env_guard();
    let h = harness(&["hey jarvis, play..."]).await;
    let first = listen(&h.state, "wakeword").await;
    assert_continuation_opened(&h, &first, "play").await;
}

#[tokio::test]
async fn stop_with_ellipsis_routes_as_stop_not_a_continuation() {
    let _guard = env_guard();
    let h = harness(&["jarvis, stop..."]).await;
    let body = listen(&h.state, "wakeword").await;
    assert!(
        body["result"].get("expecting_followup").is_none(),
        "body: {body}"
    );
    assert!(h.state.conversation.pending().await.is_none());
    assert_eq!(boops(&h), 0);
}

#[tokio::test]
async fn wake_phrase_with_ellipsis_is_not_a_continuation() {
    let _guard = env_guard();
    let h = harness(&["hey jarvis..."]).await;
    let body = listen(&h.state, "wakeword").await;
    assert_eq!(
        body["result"]["stripped_empty"],
        json!(true),
        "body: {body}"
    );
    assert!(
        h.state.conversation.pending().await.is_none(),
        "an empty prefix stays on the stripped-empty path"
    );
}

#[tokio::test]
async fn never_mind_drops_the_prefix() {
    let _guard = env_guard();
    let h = harness(&["jarvis, put eggs on the...", "never mind", "shopping list"]).await;
    let _ = listen(&h.state, "wakeword").await;
    let reply = listen(&h.state, "follow_up").await;
    assert_eq!(
        reply["result"]["follow_up"],
        json!("dismissed"),
        "body: {reply}"
    );
    assert!(h.state.conversation.pending().await.is_none());
    // A later capture routes UN-joined: "shopping list" alone adds nothing.
    let _ = listen(&h.state, "follow_up").await;
    assert!(h.bridge_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn expired_window_drops_the_prefix() {
    let _guard = env_guard();
    let h = harness(&["jarvis, put eggs on the...", "shopping list"]).await;
    let _ = listen(&h.state, "wakeword").await;
    // Age the window past its deadline (same pending, expired deadline).
    let pending = h.state.conversation.pending().await.expect("pending");
    h.state
        .conversation
        .open_follow_up(pending, Instant::now() - Duration::from_millis(1), 0)
        .await;
    let _ = listen(&h.state, "follow_up").await;
    assert!(
        h.bridge_calls.lock().unwrap().is_empty(),
        "after expiry the reply routes un-joined"
    );
}

#[tokio::test]
async fn new_wake_drops_the_prefix() {
    let _guard = env_guard();
    let h = harness(&["jarvis, put eggs on the...", "shopping list"]).await;
    let first = listen(&h.state, "wakeword").await;
    assert_continuation_opened(&h, &first, "put eggs on the").await;
    // A new wake, the way the satellite signals one. The handler bumps the
    // epoch first; this harness has no resolver, so the duck that follows
    // answers 503 — the supersede is what this test is about.
    let _ = router(h.state.clone())
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(axum::body::Body::empty())
                .expect("request"),
        )
        .await
        .expect("listening/start");
    assert!(h.state.conversation.pending().await.is_none());
    // Had the prefix survived, this follow-up capture would join it and add
    // "eggs"; dropped, "shopping list" alone adds nothing.
    let _ = listen(&h.state, "follow_up").await;
    assert!(h.bridge_calls.lock().unwrap().is_empty());
}

/// Every `.json` activation record in `dir`, once `n` exist.
async fn await_activations(dir: &std::path::Path, n: usize) -> Vec<Value> {
    for _ in 0..100 {
        let mut records = Vec::new();
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            if e.file_name().to_string_lossy().ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                    records.push(v);
                }
            }
        }
        if records.len() >= n {
            return records;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("fewer than {n} activation records written");
}

#[tokio::test]
async fn truncated_capture_and_joined_turn_each_record_an_activation() {
    let _guard = env_guard();
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let h = harness_with(
        &["jarvis, put eggs on the...", "shopping list."],
        Some(tmp.path()),
    )
    .await;

    let _ = listen(&h.state, "wakeword").await;
    let records = await_activations(tmp.path(), 1).await;
    assert_eq!(records.len(), 1, "{records:?}");
    let opened = &records[0];
    assert_eq!(opened["intent"]["skill"], json!("continuation"), "{opened}");
    assert_eq!(
        opened["intent"]["command"],
        json!("continuation_opened"),
        "{opened}"
    );
    assert_eq!(opened["outcome"], json!("success"), "{opened}");
    assert_eq!(
        opened["asr"]["transcript"],
        json!("put eggs on the..."),
        "{opened}"
    );

    let _ = listen(&h.state, "follow_up").await;
    let records = await_activations(tmp.path(), 2).await;
    assert_eq!(records.len(), 2, "{records:?}");
    let joined = records
        .iter()
        .find(|r| r["intent"]["command"] == json!("add_to_shopping_list"))
        .expect("joined turn's activation");
    assert_eq!(
        joined["asr"]["transcript"],
        json!("put eggs on the shopping list."),
        "the activation records the command that ran: {joined}"
    );
}
