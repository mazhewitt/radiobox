//! activations-buffer: the `/listen` activation record carries the ASR info
//! and the per-skill intent for the regex fast paths (BBC live station,
//! timer, playback control) and for the BBC scoped-LLM fallthrough.
//!
//! Each test drives `/listen` end-to-end with a stub gRPC ASR returning a
//! fixed transcript, then reads the written `<stem>.json`.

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
use wiremock::matchers::{body_string_contains, method, path};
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

/// Resolver stub answering with contract bodies only.
async fn spawn_contract_resolver(play_case: &str) -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract(play_case)))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    resolver
}

/// Drive one `/listen` turn whose ASR transcript is `transcript`; return the
/// activation record written for it.
async fn listen_and_read_record(transcript: &'static str, cfg: Config) -> Value {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = cfg;
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-activation-intent",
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

// spec: activations-buffer/asr-regex-fast-path-record-carries-asr-per-skill-intent
#[tokio::test]
async fn asr_regex_play_radio_four_record_carries_asr_and_bbc_intent() {
    let _guard = env_guard();
    // Any LLM call would be a routing bug; point Ollama at a dead port.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
    let resolver = spawn_contract_resolver("play/live-radio").await;
    let cfg = Config {
        resolver_url: resolver.uri(),
        ..test_config()
    };

    let parsed = listen_and_read_record("  Play Radio Four  ", cfg).await;

    assert_eq!(parsed["asr"]["transcript"], json!("play radio four"), "{parsed}");
    assert!(
        parsed["asr"]["engine"].as_str().is_some_and(|s| !s.is_empty()),
        "{parsed}"
    );
    assert!(
        parsed["asr"]["dur_ms_server"].as_u64().is_some_and(|n| n > 0),
        "{parsed}"
    );
    assert_eq!(parsed["intent"]["skill"], json!("bbc"), "{parsed}");
    assert_eq!(parsed["intent"]["via"], json!("regex"), "{parsed}");
    assert_eq!(parsed["intent"]["command"], json!("play_live_radio"), "{parsed}");
    assert_eq!(
        parsed["intent"]["args"]["station"],
        json!("bbc_radio_fourfm"),
        "{parsed}"
    );
    assert_eq!(parsed["outcome"], json!("success"), "{parsed}");
    assert!(
        parsed.get("error").is_none_or(Value::is_null),
        "error must be absent: {parsed}"
    );
}

// spec: activations-buffer/timer-regex-record-carries-per-skill-intent
#[tokio::test]
async fn timer_regex_record_carries_timer_intent() {
    let _guard = env_guard();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let parsed = listen_and_read_record("set a five minute timer", test_config()).await;

    assert_eq!(parsed["intent"]["skill"], json!("timer"), "{parsed}");
    assert_eq!(parsed["intent"]["via"], json!("regex"), "{parsed}");
    assert_eq!(parsed["intent"]["command"], json!("start_timer"), "{parsed}");
    assert_eq!(parsed["intent"]["args"]["duration_secs"], json!(300), "{parsed}");
}

// spec: activations-buffer/playback-control-regex-record-carries-per-skill-intent
#[tokio::test]
async fn playback_control_regex_record_carries_playback_control_intent() {
    let _guard = env_guard();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
    let resolver = spawn_contract_resolver("play/live-radio").await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    let cfg = Config {
        resolver_url: resolver.uri(),
        ..test_config()
    };

    let parsed = listen_and_read_record("pause", cfg).await;

    assert_eq!(parsed["intent"]["skill"], json!("playback-control"), "{parsed}");
    assert_eq!(parsed["intent"]["via"], json!("regex"), "{parsed}");
    assert_eq!(parsed["intent"]["command"], json!("playback_control"), "{parsed}");
    assert_eq!(parsed["intent"]["args"]["action"], json!("pause"), "{parsed}");
}

// spec: activations-buffer/bbc-fallthrough-llm-record-carries-per-skill-intent
#[tokio::test]
async fn bbc_open_vocab_title_llm_record_carries_bbc_llm_intent() {
    let _guard = env_guard();
    // One Ollama for both LLM calls, told apart by request shape: the skill
    // picker (no `tools`) answers `bbc`; BbcSkill's scoped extraction
    // (`tools` present) answers a `play_audio` tool call.
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_string_contains("\"tools\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": {
                "role": "assistant",
                "tool_calls": [{ "function": {
                    "name": "play_audio",
                    "arguments": {
                        "name": "the quizzical hour",
                        "heard_text": "play the quizzical hour"
                    }
                } }]
            },
            "done": true,
            "done_reason": "stop"
        })))
        .with_priority(1)
        .mount(&ollama)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "role": "assistant", "content": "bbc" },
            "done": true,
            "done_reason": "stop"
        })))
        .with_priority(2)
        .mount(&ollama)
        .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.uri());
    let resolver = spawn_contract_resolver("play/tier1").await;
    let cfg = Config {
        resolver_url: resolver.uri(),
        skill_picker_enabled: true,
        ..test_config()
    };

    let parsed = listen_and_read_record("play the quizzical hour", cfg).await;

    assert_eq!(parsed["intent"]["skill"], json!("bbc"), "{parsed}");
    assert_eq!(parsed["routing"]["picker_pick"], json!("bbc"), "{parsed}");
    assert_eq!(parsed["intent"]["via"], json!("llm"), "{parsed}");
    // command + args are the Gemma tool call's.
    assert_eq!(parsed["intent"]["command"], json!("play_audio"), "{parsed}");
    assert_eq!(
        parsed["intent"]["args"]["name"],
        json!("the quizzical hour"),
        "{parsed}"
    );
}
