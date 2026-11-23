//! speech-understanding: an addressed courtesy sign-off ("Thank you,
//! jarvis.") that the wake-only rule strips to empty must end as a silent
//! courtesy turn, not take the late-boop re-prompt; a genuine wake-only
//! utterance still does.
//!
//! This file holds ONE test on purpose: it installs a process-global
//! capturing tracing subscriber to read the `wake.stripped_empty_courtesy`
//! INFO line, and tracing's per-callsite interest cache races when other
//! tests in the same binary reach the callsite first (see
//! `a10_gate_nudge_turn_id.rs`).

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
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

fn recv_span(lines: &[String]) -> Value {
    lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["stage"] == "orch.recv")
        .expect("orch.recv span emitted")
}

// spec: speech-understanding/a-courtesy-phrase-addressed-to-the-wake-name-ends-silently-instead-of-re-prompting
// spec: speech-understanding/a-courtesy-sign-off-that-strips-to-empty-is-not-short-circuited
#[tokio::test]
async fn addressed_courtesy_ends_silently_while_a_genuine_wake_only_utterance_still_reprompts() {
    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("the only subscriber in this binary");

    let _guard = env_guard();
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    // Nothing listens here: reaching the LLM would fail and speak a backstop.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    // --- "Thank you, jarvis." on the wakeword source ---
    let (satellite, canned) = spawn_canned_satellite().await;
    let (piper, piper_calls) = spawn_piper_capturing_text().await;
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub("Thank you, jarvis.").await;
    // The satellite client is a no-op under dry_run; a boop must reach the stub.
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.no_route_wake_confidence = 0.80;

    let state = ServerState::new(cfg.clone()).expect("server state");
    let token = state.conversation.start(&state).await;
    test_capture_start();
    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-courtesy-wake-only-1",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.95"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: Value = serde_json::from_slice(&body).expect("listen body JSON");

    assert_eq!(json["ok"], json!(true));
    assert_eq!(json["tool"], json!("courtesy"), "courtesy claim ends the turn: {json}");
    assert!(
        json["result"].get("expecting_reprompt").is_none(),
        "a sign-off must not re-prompt: {json}"
    );
    assert!(
        canned.lock().unwrap().play_canned.is_empty(),
        "no boop on a courtesy sign-off: {:?}",
        canned.lock().unwrap().play_canned
    );
    assert!(
        piper_calls.lock().unwrap().is_empty(),
        "nothing spoken on a courtesy turn: {:?}",
        piper_calls.lock().unwrap()
    );
    assert_ne!(
        state.conversation.current().await,
        Some(token),
        "the listen window must not be held open after a courtesy turn"
    );
    let span = recv_span(&test_capture_take());
    assert_eq!(span["attrs"]["outcome"], json!("courtesy"), "span: {span}");
    assert!(span["attrs"].get("reprompt").is_none(), "span: {span}");
    let text = logs.text();
    assert!(
        text.contains("INFO") && text.contains("wake.stripped_empty_courtesy"),
        "wake.stripped_empty_courtesy must be logged at INFO: {text}"
    );

    // --- a genuine wake-only utterance is unaffected ---
    let (satellite2, canned2) = spawn_canned_satellite().await;
    let mut cfg2 = cfg;
    cfg2.asr_url = spawn_asr_stub("hey jarvis.").await;
    cfg2.satellite_url = satellite2.base_url.clone();
    let state2 = ServerState::new(cfg2).expect("server state");
    let token2 = state2.conversation.start(&state2).await;
    let response = router(state2.clone())
        .oneshot(multipart_listen_request(
            "rb-courtesy-wake-only-2",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.95"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: Value = serde_json::from_slice(&body).expect("listen body JSON");
    assert_eq!(json["result"]["stripped_empty"], json!(true), "{json}");
    assert_eq!(json["result"]["expecting_reprompt"], json!(true), "{json}");
    assert_eq!(canned2.lock().unwrap().play_canned, vec!["boop".to_string()]);
    assert_eq!(state2.conversation.current().await, Some(token2));

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}
