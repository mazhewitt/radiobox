//! `spotify-degraded-stop`: a spoken "stop" while Spotify is the current
//! provider and the Web API client is `Degraded` short-circuits before any
//! Web API call, signals the host force-stop trigger (the sentinel the
//! `radiobox-librespot-forcestop` path unit watches to restart librespot),
//! and speaks a confirmation that the speaker is being stopped.
//!
//! Drives a real `/listening/start` + `/listen` turn (ASR stubbed). The host
//! side (path unit -> oneshot -> librespot restart) is proven by
//! `deploy/_lib/tests/test_forcestop_path_trigger_restart.py`.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::{Provider, SpotifyClient};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::MockServer;

async fn spawn_resolver() -> TestServer {
    let router = Router::new().fallback(move |_method: Method, uri: Uri| async move {
        let body = match uri.path() {
            "/pause" => contract("state/paused"),
            "/stop" => contract("state/stopped"),
            "/unpause" => contract("unpause/playing"),
            "/state" => contract("state/playing-live"),
            _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
        };
        (StatusCode::OK, Json(body)).into_response()
    });
    spawn_server(router).await
}

struct FixedAsr(&'static str);

#[tonic::async_trait]
impl Asr for FixedAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.0.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(FixedAsr(transcript)))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("parse json")
}

async fn wake(app: &Router) -> u64 {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await["result"]["listen_token"]
        .as_u64()
        .expect("listen_token")
}

async fn listen(app: &Router, token: u64) -> (StatusCode, Value) {
    let boundary = "radiobox-degraded-stop";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nwakeword\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"listen_token\"\r\n\r\n{token}\r\n\
         --{boundary}--\r\n"
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listen")
                .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .expect("listen");
    let status = response.status();
    (status, body_json(response).await)
}

/// Poll the Piper capture until `want` was spoken or the deadline passes.
async fn wait_for_spoken(texts: &Arc<Mutex<Vec<String>>>, want: &str) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let spoken = texts.lock().expect("piper texts").clone();
        if spoken.iter().any(|t| t == want) || Instant::now() >= deadline {
            return spoken;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// spec: spotify-degraded-stop/degraded-stop-force-stops-the-speaker
#[tokio::test]
async fn degraded_voice_stop_skips_web_api_signals_forcestop_and_speaks_confirmation() {
    let _guard = env_guard();
    let dir = tempfile::TempDir::new().unwrap();
    let sentinel = dir.path().join("reclaim/forcestop.request");
    let spotify_accounts = MockServer::start().await;
    let spotify_api = MockServer::start().await;
    let (piper, spoken_texts) = spawn_piper_capturing_text().await;
    let (satellite, _satellite_calls) = spawn_canned_satellite().await;
    let resolver = spawn_resolver().await;

    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_asr_stub("stop").await;
    // Missing token file: the Spotify client is Degraded (refresh token gone).
    let token_path = dir.path().join("spotify-token-missing.json");
    cfg.spotify_token_path = token_path.clone();
    cfg.forcestop_enabled = true;
    cfg.forcestop_sentinel_path = sentinel.clone();
    cfg.forcestop_cooldown_ms = 50;
    let base = ServerState::new(cfg).expect("server state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    // Any Web API traffic would land on these doubles.
    inner.spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path)
            .with_endpoints(spotify_accounts.uri(), spotify_api.uri()),
    );
    // Spotify is the current provider (music playing on the kitchen device).
    inner.playback.seed_provider_for_test(Provider::Spotify);
    let state = Arc::new(inner);
    assert!(
        state.spotify_client.is_degraded().await.is_some(),
        "pre-condition: the Spotify client is Degraded"
    );
    let app = router(state.clone());

    let token = wake(&app).await;
    let (status, body) = listen(&app, token).await;

    assert_eq!(status, StatusCode::OK, "stop: {body}");
    assert_eq!(body["result"]["outcome"], json!("degraded_force_stop"), "stop: {body}");

    // THEN the pre-flight degraded check short-circuits before any Web API call.
    let api_calls = spotify_api.received_requests().await.unwrap_or_default();
    assert!(api_calls.is_empty(), "no Web API call on a degraded stop: {api_calls:?}");
    let token_calls = spotify_accounts.received_requests().await.unwrap_or_default();
    assert!(token_calls.is_empty(), "no token refresh on a degraded stop: {token_calls:?}");

    // AND the host force-stop trigger is signalled (the sentinel the path unit
    // watches to restart radiobox-librespot).
    assert!(sentinel.is_file(), "a degraded stop must write the force-stop sentinel");

    // AND a confirmation that the speaker is being stopped is spoken.
    let spoken = wait_for_spoken(&spoken_texts, "Stopping the speaker.").await;
    assert!(
        spoken.iter().any(|t| t == "Stopping the speaker."),
        "the stop confirmation must be spoken: {spoken:?}"
    );
}
