//! skill-routing: the playback-control regex claim for "Jarvis, stop.",
//! driven end to end through `/listen` with a stub gRPC ASR
//! and a non-wakeword source (so the wake-phrase strip is bypassed and the
//! transcript reaches the skills verbatim). The unit-level halves live in
//! `src/skills/playback_control/skill_routing_regex_claims_tests.rs`.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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

/// Drive one `/listen` turn from a non-wakeword source; return the
/// activation record written for it.
async fn listen_unstripped(transcript: &'static str, cfg: Config) -> Value {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = cfg;
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-skill-routing-playback",
            "RIFFfakeWAVE-payload",
            Some("say"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    await_activation_json(tmp.path()).await
}

/// Resolver stub answering with contract bodies only.
async fn spawn_contract_resolver() -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    resolver
}

// spec: skill-routing/jarvis-stop-regex-claims-to-playbackcontrolskill-stop-via-say
#[tokio::test]
async fn jarvis_comma_stop_unstripped_is_regex_claimed_without_the_aggregator() {
    let _guard = env_guard();
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&ollama)
        .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.uri());
    let resolver = spawn_contract_resolver().await;
    let cfg = Config {
        resolver_url: resolver.uri(),
        ..test_config()
    };

    let record = listen_unstripped("Jarvis, stop.", cfg).await;

    assert_eq!(record["intent"]["skill"], json!("playback-control"), "{record}");
    assert_eq!(record["intent"]["via"], json!("regex"), "{record}");
    assert_eq!(record["intent"]["command"], json!("playback_control"), "{record}");
    assert_eq!(record["intent"]["args"]["action"], json!("stop"), "{record}");
    ollama.verify().await;
}
