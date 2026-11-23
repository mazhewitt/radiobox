//! skill-routing: the waste-collection skill's regex claim and its
//! picker-routed dispatch, driven end to end through `/listen` with the
//! production router (picker enabled). The skill's LLM calls
//! (`VoiceConfig::for_intent`) and the picker both read `OLLAMA_BASE_URL`,
//! which each test points at one wiremock "ollama"; the tests count the
//! requests that server received.

mod http_common;

use std::sync::Arc;

use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, WasteCollectionSkill};
use radiobox_voice::skill::{Skill, Utterance};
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

async fn requests_received(ollama: &MockServer) -> Vec<String> {
    ollama
        .received_requests()
        .await
        .expect("request recording")
        .into_iter()
        .map(|r| r.url.path().to_string())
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
            "rb-skill-routing-waste",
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

// spec: skill-routing/cardboard-query-claims-via-regex
#[tokio::test]
async fn cardboard_query_is_claimed_by_waste_collection_regex_and_answered_with_no_llm_call() {
    let _guard = env_guard();
    // Would route the turn to waste-collection if the picker were asked.
    let ollama = ollama_answering("waste-collection").await;
    let _env = OllamaEnv::set(&ollama);
    let utterance = "when is the next cardboard collection?";
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let state = ServerState::new(listen_config(utterance, &tmp).await).expect("state");

    // THEN WasteCollectionSkill.claim returns Some.
    let ctx = OrchestratorContext::new(state.clone());
    let claim = WasteCollectionSkill::new()
        .claim(&ctx, &Utterance::text(utterance))
        .await
        .expect("the waste-collection regex must claim a cardboard query");
    assert_eq!(claim.diagnostic.as_deref(), Some("waste-collection"));

    // WHEN the orchestrator receives the utterance.
    let (body, parsed) = listen_once(state, &tmp).await;

    // The claim phase took it, and the intent is NextCollection { Karton }.
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("waste-collection"), "{parsed}");
    assert_eq!(parsed["intent"]["via"], json!("regex"), "{parsed}");
    assert_eq!(parsed["intent"]["args"]["intent"], json!("next"), "{parsed}");
    assert_eq!(parsed["intent"]["args"]["stream"], json!("karton"), "{parsed}");
    assert_eq!(body["tool"], json!("waste_collection_query"), "{body}");
    assert_eq!(body["result"]["stream"], json!("karton"), "{body}");

    // AND dispatch proceeds with no LLM call (neither picker nor skill).
    assert_eq!(requests_received(&ollama).await, Vec::<String>::new());
}

// spec: skill-routing/picker-routed-dispatch
#[tokio::test]
async fn picker_routed_waste_turn_the_regex_misses_returns_the_unknown_stream_failure() {
    let _guard = env_guard();
    let ollama = ollama_answering("waste-collection").await;
    let _env = OllamaEnv::set(&ollama);
    let utterance = "next pickup of the brown stuff";
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let state = ServerState::new(listen_config(utterance, &tmp).await).expect("state");

    // WHEN the regex does not claim ...
    let ctx = OrchestratorContext::new(state.clone());
    assert!(
        WasteCollectionSkill::new()
            .claim(&ctx, &Utterance::text(utterance))
            .await
            .is_none(),
        "the waste-collection regex must not claim an ASR-degraded turn"
    );

    let (body, parsed) = listen_once(state, &tmp).await;

    // AND the picker routes the turn to waste-collection ...
    assert_eq!(parsed["routing"]["picker_pick"], json!("waste-collection"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("waste-collection"), "{parsed}");

    // THEN dispatch returns the unknown-stream failure.
    assert_eq!(parsed["intent"]["args"]["intent"], json!("unknown_stream"), "{parsed}");
    assert_eq!(body["result"]["state"], json!("unknown_stream"), "{body}");
    assert!(
        body["result"]["spoken"]
            .as_str()
            .unwrap_or_default()
            .starts_with("I didn't catch which collection you meant"),
        "{body}"
    );
    // The one LLM request is the picker's: the skill adds none.
    assert_eq!(requests_received(&ollama).await, vec!["/api/chat".to_string()]);
}
