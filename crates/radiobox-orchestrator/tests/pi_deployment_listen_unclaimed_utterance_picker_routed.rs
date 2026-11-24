//! pi-deployment: with the skill picker on (as on the Pi), a `/listen`
//! utterance that no regex-claim or scoped-keyword-claim matches is routed
//! via the picker: the activation record says `route_path=picker_routed`
//! with a `picker_kind`, and the turn's `voice.intent` span is the scoped
//! one naming the picked skill.
//!
//! Driven end-to-end with a stub gRPC ASR (fixed transcript) and a stub
//! Ollama: a request without `tools` is the LLM skill picker (answered
//! `bbc`); a request with `tools` is BBC's scoped extraction (answered
//! with a `play_audio` tool call).

mod http_common;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::PickerKind;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

// The spec's example, "find me a podcast about climate", is claimed by
// Spotify's keyword claim here, so it is not an unclaimed utterance; this
// one matches no claim.
const UTTERANCE: &str = "tell me something about the history of science";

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

async fn spawn_bbc_picking_ollama() -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(|Json(body): Json<Value>| async move {
                let message = if body.get("tools").is_none() {
                    json!({ "role": "assistant", "content": "bbc" })
                } else {
                    json!({
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{ "function": {
                            "name": "play_audio",
                            "arguments": { "query": "history of science", "heard_text": UTTERANCE }
                        }}]
                    })
                };
                Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
            }),
        );
    spawn_server(router).await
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

// spec: pi-deployment/unclaimed-free-form-utterance-is-routed-via-the-picker-on-the-pi
#[tokio::test(flavor = "multi_thread")]
async fn unclaimed_listen_utterance_is_picker_routed_with_scoped_bbc_voice_intent_span() {
    let _guard = env_guard();
    let ollama = spawn_bbc_picking_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (piper, _spoken) = spawn_piper_capturing_text().await;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = config_with_tts_satellite(&piper.base_url, "http://127.0.0.1:1");
    cfg.skill_picker_enabled = true;
    cfg.skill_picker_kind = PickerKind::Llm;
    cfg.asr_url = spawn_asr_stub().await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async move {
            let response = app
                .oneshot(multipart_listen_request(
                    "rb-pi-picker-routed",
                    "RIFFfakeWAVE-payload",
                    Some("wakeword"),
                    None,
                    None,
                    None,
                ))
                .await
                .expect("listen response");
            // No resolver is running, so the BBC play itself fails; the
            // scenario is about routing, not the playback outcome.
            axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("listen body");
        });
    });
    let lines = test_capture_take();
    std::env::remove_var("OLLAMA_BASE_URL");

    let record = await_activation_json(tmp.path()).await;
    let routing = &record["routing"];
    assert_eq!(routing["route_path"], json!("picker_routed"), "{record}");
    assert_ne!(routing["route_path"], json!("aggregator_fallthrough"));
    assert_eq!(routing["picker_pick"], json!("bbc"), "{record}");
    let kind = routing["picker_kind"].as_str().expect("picker_kind set");
    assert!(
        ["classifier", "classifier_fallback_llm", "llm"].contains(&kind),
        "picker_kind {kind:?}"
    );
    assert_eq!(kind, "llm", "LLM picker configured, so the direct LLM path");

    let spans: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["stage"] == "voice.intent")
        .collect();
    assert_eq!(spans.len(), 1, "one voice.intent span: {lines:?}");
    assert_eq!(spans[0]["attrs"]["scope"], json!("scoped"), "{}", spans[0]);
    assert_eq!(spans[0]["attrs"]["skill"], json!("bbc"), "{}", spans[0]);
}
