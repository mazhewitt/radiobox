//! `/listen` end-to-end proof that a prose-salvaged `start_timer` arms the
//! timer but speaks the announce+undo confirmation, flags the result
//! `salvaged: true`, and logs `state_change.salvaged=true` for the nightly
//! turn audit.
//!
//! The audit line is written with `eprintln!` (`skills/timer.rs`), which the
//! libtest harness swallows in-process. So the test re-runs itself as a child
//! process with `--nocapture` and reads the child's real stderr; the child
//! drives the turn and asserts everything else.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const CHILD_ENV: &str = "RADIOBOX_SALVAGED_TIMER_LISTEN_CHILD";
const TEST_NAME: &str = "salvaged_start_timer_on_listen_arms_speaks_announce_undo_and_logs_audit_line";
const TRANSCRIPT: &str = "forward wine, 25 minutes.";

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: TRANSCRIPT.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

/// The turn itself, run only inside the child process.
async fn drive_salvaged_listen_turn() {
    let _guard = env_guard();
    // The scoped timer extraction returns prose, not a tool call, so
    // `ollama.rs` recovers it via prose-salvage (`ToolCall.salvaged`).
    let ollama = spawn_ollama_picker_and_prose_stub(
        "timer",
        "start_timer(duration_secs=1500, heard_text='forward wine, 25 minutes.')".to_string(),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let asr_url = spawn_asr_stub().await;
    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.asr_url = asr_url;
    cfg.skill_picker_enabled = true;
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    let response = app
        .oneshot(multipart_listen_request(
            "rb-salvaged-timer-1",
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

    assert_eq!(json["tool"], Value::String("start_timer".into()), "{json}");
    assert_eq!(json["result"]["duration_secs"], json!(1500), "{json}");
    assert_eq!(
        json["result"]["salvaged"],
        Value::Bool(true),
        "the result payload must carry salvaged: true: {json}"
    );

    // THEN: a 1500-second timer is recorded via TimerService::set.
    let timers = state.timer_service.snapshot();
    assert_eq!(timers.len(), 1, "exactly one timer armed: {timers:?}");
    assert_eq!(timers[0].duration, Duration::from_secs(1500));

    // AND: the exact announce+undo wording, via Piper, not the canned ack.
    assert!(
        sat_calls.lock().unwrap().play_canned.is_empty(),
        "the canned 'Timer set for 25 minutes' WAV must not be played"
    );
    let spoken = piper_texts.lock().unwrap().clone();
    assert_eq!(
        spoken,
        vec!["Started a timer for 25 minutes — say cancel to undo.".to_string()],
    );
}

// spec: voice-timers/salvaged-start-timer-arms-but-speaks-an-announce-undo-confirmation
#[test]
fn salvaged_start_timer_on_listen_arms_speaks_announce_undo_and_logs_audit_line() {
    if std::env::var_os(CHILD_ENV).is_some() {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(drive_salvaged_listen_turn());
        return;
    }

    let exe = std::env::current_exe().expect("test binary path");
    let output = std::process::Command::new(exe)
        .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, "1")
        .output()
        .expect("run child test process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child turn failed\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
    );
    assert!(
        stdout.contains("1 passed"),
        "child must actually run the turn\n{stdout}"
    );

    // AND: the dispatch is logged with state_change.salvaged=true.
    let audit_line = stderr
        .lines()
        .find(|l| l.contains("state_change.salvaged=true"))
        .unwrap_or_else(|| panic!("no state_change.salvaged=true log line\n{stderr}"));
    assert!(audit_line.contains("tool=start_timer"), "{audit_line}");
    assert!(audit_line.contains(TRANSCRIPT), "{audit_line}");
}
