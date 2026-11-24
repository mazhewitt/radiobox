//! spotify-playback: with no usable refresh token the orchestrator is in
//! the Spotify-unauthorised degraded state. A "play the Beatles on
//! Spotify" turn driven end to end through `/listen` is claimed by the
//! Spotify skill, answered with the spoken authorisation error, never
//! touches the Spotify Web API, and is recorded as a claimed spotify turn
//! with outcome `error`.

mod http_common;

use std::sync::Arc;

use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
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

/// Polls the activations directory for the turn's record (bounded deadline).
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

/// The text of every `/speak` request the TTS mock received, in order.
async fn spoken_texts(tts: &MockServer) -> Vec<String> {
    tts.received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/speak")
        .map(|r| {
            let body: Value = serde_json::from_slice(&r.body).unwrap();
            body["text"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

// spec: spotify-playback/degraded-state-produces-a-spoken-error-on-spotify-utterance
#[tokio::test]
async fn degraded_spotify_utterance_speaks_the_authorisation_error_without_api_calls() {
    let _guard = env_guard();
    let tmp = tempfile::TempDir::new().expect("tempdir");
    // Every Spotify endpoint (accounts + Web API) and the scoped LLM point
    // at one recording mock that has no routes: any call would be recorded.
    let spotify = MockServer::start().await;
    let resolver = MockServer::start().await;
    // The scoped LLM is never needed to refuse a degraded turn; point it at
    // a route-less mock so a stray call cannot reach a real model.
    let ollama = MockServer::start().await;
    let _ollama_env = OllamaEnv::set(&ollama);
    let tts = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 10, "audio_out": "default",
            "voice": "test", "chars": 1,
        })))
        .mount(&tts)
        .await;

    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub("play the Beatles on Spotify").await;
    cfg.resolver_url = resolver.uri();
    cfg.dry_run = false;
    cfg.tts_url = tts.uri();
    cfg.tts_enabled = true;
    cfg.satellite_url = tts.uri();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().join("activations");
    std::fs::create_dir_all(&cfg.activations_dir).unwrap();
    // WHEN the orchestrator is in the degraded state: no token file.
    cfg.spotify_token_path = tmp.path().join("missing-spotify-token.json");
    cfg.subsystems.spotify_accounts_base = spotify.uri();
    cfg.subsystems.spotify_api_base = spotify.uri();
    let activations_dir = cfg.activations_dir.clone();

    let state: Arc<ServerState> = ServerState::new(cfg).expect("state");
    assert!(
        state.spotify_client.is_degraded().await.is_some(),
        "a missing token file must leave the Spotify client degraded"
    );

    let _response = router(state)
        .oneshot(multipart_listen_request(
            "rb-spotify-degraded",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    // THEN the spoken response is the authorisation error.
    assert_eq!(
        spoken_texts(&tts).await,
        vec!["Sorry, Spotify isn't authorised right now.".to_string()]
    );

    // AND the activation record: claimed, skill spotify, outcome error.
    let record = await_activation_json(&activations_dir).await;
    assert_eq!(record["routing"]["route_path"], json!("claimed"), "{record}");
    assert_eq!(record["intent"]["skill"], json!("spotify"), "{record}");
    assert_eq!(record["outcome"], json!("error"), "{record}");

    // AND no Spotify Web API (or accounts) call was attempted.
    let calls = spotify.received_requests().await.expect("recording on");
    assert!(
        calls.is_empty(),
        "no Spotify call expected in the degraded state: {:?}",
        calls.iter().map(|r| r.url.to_string()).collect::<Vec<_>>()
    );
}
