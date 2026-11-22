//! skill-routing: a timer utterance with a numeric duration is a regex
//! claim — it never reaches the picker (and so never reaches maths), and
//! the `/listen` activation record attributes it to `timer` on the
//! `claimed` route path.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, TimerSkill};
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const UTTERANCE: &str = "set a timer for five minutes";

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: UTTERANCE.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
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

// spec: skill-routing/timer-phrasing-with-a-duration-never-routes-to-maths
#[tokio::test]
async fn timer_phrasing_with_a_duration_is_claimed_and_never_reaches_the_picker() {
    let _guard = env_guard();

    // A picker-backing "ollama" that would answer `maths` if consulted; the
    // assertion is on the request count.
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "content": "maths" }
        })))
        .mount(&ollama)
        .await;
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.uri());

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub().await;
    cfg.skill_picker_enabled = true;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    // THEN TimerSkill::claim returns a non-empty claim.
    let ctx = OrchestratorContext::new(ServerState::new(cfg.clone()).expect("ctx state"));
    let claim = TimerSkill::new()
        .claim(&ctx, &Utterance::text(UTTERANCE))
        .await
        .expect("TimerSkill must claim a timer-with-duration utterance");
    assert!(
        claim.stored_resolved.is_some(),
        "the timer claim must carry its resolved command"
    );

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-timer-claim",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let parsed = await_activation_json(tmp.path()).await;
    assert_eq!(
        parsed["routing"]["route_path"],
        json!("claimed"),
        "{parsed}"
    );
    assert_eq!(parsed["intent"]["skill"], json!("timer"), "{parsed}");
    assert!(parsed["routing"]["picker_pick"].is_null(), "{parsed}");

    let picker_calls = ollama
        .received_requests()
        .await
        .expect("request recording")
        .into_iter()
        .filter(|r| r.url.path() == "/api/chat")
        .count();
    assert_eq!(picker_calls, 0, "the picker must never be invoked");

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}
