//! `weather-forecast`: the weather skill's turn composes with the generic
//! end-of-listen path. When the wake ducked playing BBC audio, the
//! forecast turn ends with a resume (`/unpause`) and `PlaybackIntent`
//! back at `Playing`; when the user had stopped the audio on a prior
//! turn, the forecast turn ends with no resume and the audio stays
//! stopped.
//!
//! Real turns over HTTP against a contract-backed resolver stub, a
//! scripted ASR stub, a tool-calling Ollama stub and an Open-Meteo stub.

mod http_common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// Resolver stub answering from the generated contracts and logging each
/// call as `"METHOD /path"`.
async fn spawn_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let router = Router::new().fallback(move |method: Method, uri: Uri| {
        let log = l.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("{method} {path}"));
            let body = match path.as_str() {
                "/pause" => contract("state/paused"),
                "/stop" => contract("state/stopped"),
                "/unpause" => contract("unpause/playing"),
                "/state" => contract("state/playing-live"),
                _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            };
            (StatusCode::OK, Json(body)).into_response()
        }
    });
    (spawn_server(router).await, log)
}

/// ASR stub that answers successive transcribe calls from a script.
struct ScriptedAsr(Mutex<VecDeque<&'static str>>);

#[tonic::async_trait]
impl Asr for ScriptedAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        let transcript = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("ASR stub called more often than scripted");
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(script: &[&'static str]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let asr = ScriptedAsr(Mutex::new(script.iter().copied().collect()));
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(asr))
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
    let boundary = "radiobox-weather-end-of-listen";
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

fn count(calls: &[String], call: &str) -> usize {
    calls.iter().filter(|c| *c == call).count()
}

fn restore_env(key: &str, prev: Option<String>) {
    match prev {
        Some(v) => std::env::set_var(key, v),
        None => std::env::remove_var(key),
    }
}

/// Builds the app with a BBC stream playing, an Ollama stub that picks
/// `weather_query`, and the ASR answering `script` in order.
async fn weather_app(
    script: &[&'static str],
) -> (Router, std::sync::Arc<ServerState>, Arc<Mutex<Vec<String>>>, Vec<TestServer>) {
    let ollama = spawn_ollama_returning_tool(
        "weather_query",
        json!({ "horizon": "today", "heard_text": "what's the weather today" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");
    let open_meteo = spawn_open_meteo_stub().await;

    let (resolver, log) = spawn_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = spawn_asr_stub(script).await;
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    state.playback.switch_provider(Provider::Bbc).await;
    state.conversation.note_provider_playing(Provider::Bbc).await;
    (app, state, log, vec![ollama, open_meteo, resolver])
}

// spec: weather-forecast/radio-resumes-after-the-weather-response-when-playback-was-ducked
#[tokio::test]
async fn weather_turn_resumes_ducked_radio_and_returns_intent_to_playing() {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let prev_now = std::env::var("RADIOBOX_WEATHER_NOW_HHMM").ok();
    let (app, state, log, _servers) = weather_app(&["what's the weather today"]).await;

    // /listening/start ducks the playing BBC stream.
    let token = wake(&app).await;
    assert!(
        matches!(state.conversation.intent().await, PlaybackIntent::ListenDucked { .. }),
        "the wake ducked the playing audio"
    );
    let after_wake = log.lock().unwrap().clone();
    assert_eq!(count(&after_wake, "POST /pause"), 1, "wake paused BBC: {after_wake:?}");
    assert_eq!(count(&after_wake, "POST /unpause"), 0, "{after_wake:?}");

    // The weather skill answers and returns its outcome.
    let (status, body) = listen(&app, token).await;
    assert_eq!(status, StatusCode::OK, "weather: {body}");
    assert_eq!(body["ok"], json!(true), "weather: {body}");
    assert_eq!(body["tool"], json!("weather_query"), "weather: {body}");
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");

    // End-of-listen resumed BBC through the resolver and the intent is Playing.
    let calls = log.lock().unwrap().clone();
    assert_eq!(count(&calls, "POST /unpause"), 1, "BBC resumed via resolver /unpause: {calls:?}");
    assert_eq!(state.conversation.intent().await, PlaybackIntent::Playing);

    restore_env("OLLAMA_BASE_URL", prev_ollama);
    restore_env("RADIOBOX_WEATHER_NOW_HHMM", prev_now);
}

// spec: weather-forecast/radio-stays-stopped-after-the-weather-response-when-user-previously-stopped
#[tokio::test]
async fn weather_turn_after_user_stop_does_not_resume_radio() {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let prev_now = std::env::var("RADIOBOX_WEATHER_NOW_HHMM").ok();
    let ollama = spawn_ollama_returning_tool(
        "weather_query",
        json!({ "horizon": "today", "heard_text": "what's the weather today" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");
    let open_meteo = spawn_open_meteo_stub().await;

    let (resolver, log) = spawn_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = spawn_asr_stub(&["stop", "what's the weather today"]).await;
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    state.playback.switch_provider(Provider::Bbc).await;
    state.conversation.note_provider_playing(Provider::Bbc).await;

    // Turn 1: "Jarvis, stop" while BBC plays.
    let token = wake(&app).await;
    assert!(
        matches!(state.conversation.intent().await, PlaybackIntent::ListenDucked { .. }),
        "the first wake ducked the playing audio"
    );
    let (status, body) = listen(&app, token).await;
    assert_eq!(status, StatusCode::OK, "stop: {body}");
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped,
        "the stop turn leaves the intent at UserStopped: {body}"
    );
    let after_stop = log.lock().unwrap().clone();
    assert_eq!(count(&after_stop, "POST /unpause"), 0, "stop does not resume: {after_stop:?}");

    // Turn 2: wake again; /listening/start sends its usual pause, which
    // leaves the intent at UserStopped.
    let token = wake(&app).await;
    let after_wake = log.lock().unwrap().clone();
    assert_eq!(
        count(&after_wake, "POST /pause"),
        count(&after_stop, "POST /pause") + 1,
        "the second wake still sends the resolver its pause: {after_wake:?}"
    );
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped,
        "the second wake does not duck stopped audio"
    );

    // "what's the weather" — the weather skill returns its forecast.
    let (status, body) = listen(&app, token).await;
    assert_eq!(status, StatusCode::OK, "weather: {body}");
    assert_eq!(body["ok"], json!(true), "weather: {body}");
    assert_eq!(body["tool"], json!("weather_query"), "weather: {body}");
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");

    // End-of-listen saw UserStopped: no resume, the audio stays stopped.
    assert_eq!(state.conversation.intent().await, PlaybackIntent::UserStopped);
    let calls = log.lock().unwrap().clone();
    assert_eq!(count(&calls, "POST /unpause"), 0, "no resume after the weather: {calls:?}");
    assert_eq!(count(&calls, "POST /play"), 0, "no re-play after the weather: {calls:?}");

    match prev_ollama {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
    match prev_now {
        Some(v) => std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", v),
        None => std::env::remove_var("RADIOBOX_WEATHER_NOW_HHMM"),
    }
}
