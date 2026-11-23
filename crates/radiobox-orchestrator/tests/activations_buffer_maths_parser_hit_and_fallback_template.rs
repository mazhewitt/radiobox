//! activations-buffer: the `/listen` activation record for picker-routed
//! maths turns that never reach a tool-call extraction — the in-skill
//! deterministic parser hit (`intent.via = "regex"`) and the polite
//! fallback template (`outcome = "refused"`).
//!
//! Each test drives `/listen` end-to-end with a stub gRPC ASR returning a
//! fixed transcript and a stub Ollama whose skill-picker call answers
//! `maths`, then reads the written `<stem>.json`.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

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
            dur_ms: 42,
            model_id: "stub-whisper".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

async fn await_activation_json(dir: &std::path::Path) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                return serde_json::from_slice(&bytes).expect("parse json");
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "activation record never written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Drive one picker-routed `/listen` turn: ASR hears `transcript`, the
/// skill picker answers `maths`, and any scoped maths extraction call gets
/// an empty reply with no tool call. Returns the activation record.
async fn listen_maths_routed(transcript: &'static str) -> Value {
    let ollama = spawn_ollama_picker_and_prose_stub("maths", String::new()).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.skill_picker_enabled = true;
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-maths-activation",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    await_activation_json(tmp.path()).await
}

// spec: activations-buffer/maths-parser-hit-record-carries-intent-via-regex
#[tokio::test]
async fn maths_parser_hit_record_carries_via_regex_and_calculate() {
    let _guard = env_guard();
    let parsed = listen_maths_routed("twenty percent of eighty").await;

    assert_eq!(parsed["intent"]["skill"], json!("maths"), "{parsed}");
    assert_eq!(parsed["intent"]["via"], json!("regex"), "{parsed}");
    assert_eq!(parsed["intent"]["command"], json!("calculate"), "{parsed}");
    assert_eq!(
        parsed["intent"]["args"]["expression"],
        json!("(20/100)*80"),
        "{parsed}"
    );
    assert_eq!(parsed["outcome"], json!("success"), "{parsed}");
}

// spec: activations-buffer/maths-fallback-template-record-carries-outcome-refused
#[tokio::test]
async fn maths_fallback_template_record_carries_via_llm_and_refused() {
    let _guard = env_guard();
    // The parser cannot read this, and the scoped Gemma call returns an
    // empty reply with no tool call, so the polite template is spoken.
    let parsed = listen_maths_routed("tell me about the purple elephant").await;

    assert_eq!(parsed["intent"]["skill"], json!("maths"), "{parsed}");
    assert_eq!(parsed["intent"]["via"], json!("llm"), "{parsed}");
    assert_eq!(parsed["outcome"], json!("refused"), "{parsed}");
    assert!(
        parsed.get("error").is_none() || parsed["error"].is_null(),
        "refused turns must not carry an error: {parsed}"
    );
}
