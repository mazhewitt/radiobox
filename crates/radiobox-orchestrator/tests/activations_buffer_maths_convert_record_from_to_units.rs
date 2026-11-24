//! activations-buffer: a parser-matched maths convert turn writes an
//! activation record carrying the value and the canonical from/to units.
//!
//! Drives `/listen` end-to-end: stub gRPC ASR hearing "how many cups in
//! 500 ml", stub Ollama whose skill-picker answers `maths` and whose scoped
//! extraction returns no tool call (so only the parser can produce args).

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

const UTTERANCE: &str = "how many cups in 500 ml";

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: UTTERANCE.to_string(),
            dur_ms: 42,
            model_id: "stub-whisper".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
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

// spec: activations-buffer/maths-convert-record-carries-from-to-units
#[tokio::test]
async fn parser_routed_maths_convert_record_carries_value_and_canonical_units() {
    let _guard = env_guard();
    let ollama = spawn_ollama_picker_and_prose_stub("maths", String::new()).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.skill_picker_enabled = true;
    cfg.asr_url = spawn_asr_stub().await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-act-maths-convert-units",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let record = await_activation_json(tmp.path()).await;

    // WHEN: picker-routed to maths and the parser matched.
    assert_eq!(record["intent"]["skill"], json!("maths"), "{record}");
    assert_eq!(record["intent"]["via"], json!("regex"), "{record}");
    // THEN / AND clauses.
    assert_eq!(record["intent"]["command"], json!("convert"), "{record}");
    assert_eq!(record["intent"]["args"]["value"], json!(500.0), "{record}");
    assert_eq!(record["intent"]["args"]["from_unit"], json!("ml"), "{record}");
    assert_eq!(record["intent"]["args"]["to_unit"], json!("cup"), "{record}");
}
