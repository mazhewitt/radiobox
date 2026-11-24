//! `weather-forecast`: on a Voice turn, a successful Gemma prose reply is
//! dispatched to the satellite via `dispatch_confirmation` and returned
//! verbatim in the envelope's `result.spoken`, with `result.state = "ok"`.
//!
//! Drives a real `/listening/start` + `/listen` turn (ASR stubbed) so the
//! weather skill runs on `Channel::Voice`. The prose is not a canned
//! phrase, so `dispatch_confirmation` speaks it through Piper; the Piper
//! stub captures the exact text it was asked to say.

mod http_common;

use std::sync::{Arc, Mutex};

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
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const PROSE: &str =
    "In Küsnacht today, a bright morning turning cloudy later, top of 18 and down to 9 tonight.";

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
    let boundary = "radiobox-weather-prose-verbatim";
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

// spec: weather-forecast/successful-gemma-prose-is-spoken-verbatim
#[tokio::test]
async fn voice_weather_turn_speaks_gemma_prose_verbatim_via_dispatch_confirmation() {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let prev_now = std::env::var("RADIOBOX_WEATHER_NOW_HHMM").ok();
    let (ollama, calls) = spawn_weather_ollama_stub("today", PROSE).await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");
    let open_meteo = spawn_open_meteo_stub().await;
    let (piper, spoken_texts) = spawn_piper_capturing_text().await;
    let (satellite, _satellite_calls) = spawn_canned_satellite().await;
    let resolver = spawn_resolver().await;

    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_asr_stub("what's the weather today").await;
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    let token = wake(&app).await;
    let (status, body) = listen(&app, token).await;

    assert_eq!(status, StatusCode::OK, "weather: {body}");
    assert_eq!(body["tool"], json!("weather_query"), "weather: {body}");
    assert_eq!(body["result"]["state"], json!("ok"), "weather: {body}");
    assert_eq!(body["result"]["spoken"], json!(PROSE), "spoken verbatim: {body}");
    {
        let c = calls.lock().expect("ollama calls");
        assert_eq!(c.prose, 1, "exactly one prose-composition call");
    }

    // The prose reached the satellite-side speech path (dispatch_confirmation
    // → Piper) exactly as Gemma composed it.
    let spoken = spoken_texts.lock().expect("piper texts").clone();
    assert!(
        spoken.iter().any(|t| t == PROSE),
        "dispatch_confirmation spoke the Gemma prose verbatim: {spoken:?}"
    );

    match prev_ollama {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
    match prev_now {
        Some(v) => std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", v),
        None => std::env::remove_var("RADIOBOX_WEATHER_NOW_HHMM"),
    }
}
