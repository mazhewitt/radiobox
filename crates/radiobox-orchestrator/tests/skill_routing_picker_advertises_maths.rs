//! skill-routing: with the skill picker enabled, the rendered picker prompt
//! advertises `maths` with its description and the picker can route a turn
//! to it. Driven end to end through `/listen` with the production router;
//! the picker reads `OLLAMA_BASE_URL`, pointed at a wiremock "ollama" whose
//! received request bodies are the rendered prompt.

mod http_common;

use std::sync::Arc;

use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct StubAsr {
    transcript: String,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.clone(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let stub = StubAsr {
        transcript: transcript.to_string(),
    };
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(stub))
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
                if let Ok(v) = serde_json::from_slice(&bytes) {
                    return v;
                }
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "activation record never written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// An "ollama" whose every chat reply is `content`: the picker reads it as
/// the skill id it picked.
async fn ollama_answering(content: &str) -> MockServer {
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "content": content }
        })))
        .mount(&ollama)
        .await;
    ollama
}

async fn request_bodies(ollama: &MockServer) -> Vec<String> {
    ollama
        .received_requests()
        .await
        .expect("request recording")
        .into_iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect()
}

async fn listen_config(transcript: &str, dir: &tempfile::TempDir) -> Config {
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.skill_picker_enabled = true;
    cfg.activations_enabled = true;
    cfg.activations_dir = dir.path().to_path_buf();
    cfg
}

/// Posts one `/listen` turn and returns its HTTP body and activation record.
async fn listen_once(state: Arc<ServerState>, dir: &tempfile::TempDir) -> (Value, Value) {
    let response = router(state)
        .oneshot(multipart_listen_request(
            "rb-skill-routing-maths",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json body");
    (body, await_activation_json(dir.path()).await)
}

/// Points `OLLAMA_BASE_URL` at `ollama` for the life of the guard.
struct OllamaEnv(Option<String>);

impl OllamaEnv {
    fn set(ollama: &MockServer) -> Self {
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", ollama.uri());
        Self(previous)
    }
}

impl Drop for OllamaEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

// spec: skill-routing/picker-advertises-maths
#[tokio::test]
async fn picker_prompt_advertises_maths_with_its_description_and_routes_to_it() {
    let _guard = env_guard();
    let ollama = ollama_answering("maths").await;
    let _env = OllamaEnv::set(&ollama);
    let tmp = tempfile::TempDir::new().expect("tempdir");
    // WHEN the orchestrator boots with the picker enabled.
    let state = ServerState::new(listen_config("how much is twelve times eleven", &tmp).await)
        .expect("state");

    let (_body, parsed) = listen_once(state, &tmp).await;

    // THEN the rendered picker prompt lists maths with its description.
    let bodies = request_bodies(&ollama).await;
    let picker_prompt = bodies.first().expect("the picker must call the LLM");
    assert!(
        picker_prompt
            .contains("- maths — quick arithmetic and unit conversions (calculate, convert)"),
        "{picker_prompt}"
    );

    // AND the picker routes the utterance to maths.
    assert_eq!(parsed["routing"]["route_path"], json!("picker_routed"), "{parsed}");
    assert_eq!(parsed["routing"]["picker_pick"], json!("maths"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("maths"), "{parsed}");
}
