//! maths-and-conversions: the in-skill parser handles "how many cups in
//! 500 ml".
//!
//! Asserts the parser's `Convert` command (canonical units, heard_text) and
//! drives `/listen` end-to-end — stub gRPC ASR hearing the utterance, stub
//! Ollama whose skill-picker answers `maths` — to read the activation
//! record's `intent.via`.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::maths::parser::parse_maths;
use radiobox_voice::ResolvedPlayable;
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

// spec: maths-and-conversions/parser-handles-how-many-cups-in-500-ml
#[tokio::test]
async fn how_many_cups_in_500_ml_parses_to_canonical_convert_via_regex() {
    // THEN the parser emits Convert { 500, "ml", "cup", heard_text }.
    let cmd = parse_maths(UTTERANCE).expect("parser matches");
    assert_eq!(cmd.heard_text, UTTERANCE);
    match cmd.playable {
        ResolvedPlayable::Convert {
            value,
            from_unit,
            to_unit,
            ingredient,
        } => {
            assert_eq!(value, 500.0);
            assert_eq!(from_unit, "ml");
            assert_eq!(to_unit, "cup");
            assert_eq!(ingredient, None);
        }
        other => panic!("expected Convert, got {other:?}"),
    }

    // WHEN MathsSkill::dispatch runs for the utterance (picker-routed /listen).
    let _guard = env_guard();
    // The scoped extraction stub answers with no tool call, so a parser miss
    // would fall to the polite template (via != regex).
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
            "rb-maths-cups-500-ml",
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

    // AND the activation record's intent.via is "regex".
    assert_eq!(record["intent"]["skill"], json!("maths"), "{record}");
    assert_eq!(record["intent"]["via"], json!("regex"), "{record}");
    assert_eq!(record["intent"]["command"], json!("convert"), "{record}");
    assert_eq!(record["outcome"], json!("success"), "{record}");
}
