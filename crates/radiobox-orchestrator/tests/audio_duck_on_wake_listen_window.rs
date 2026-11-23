//! `audio-duck-on-wake`: the listen window's end paths (watchdog, `/listen`,
//! `/listening/cancel`) and the provider-aware pause and resume around them.
//!
//! Own test binary because it installs the process-global tracing subscriber
//! (at DEBUG) to see the watchdog's `listen_watchdog_stale` line and the
//! Spotify pause WARN. The stale line is also the deterministic signal that a
//! watchdog woke and exited, so no test sleeps for a fixed time.

mod http_common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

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
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

// --- log capture --------------------------------------------------------

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    fn text(&self) -> String {
        let buf = self.0.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&buf).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn logs() -> &'static Capture {
    static LOGS: OnceLock<Capture> = OnceLock::new();
    LOGS.get_or_init(|| {
        let capture = Capture::default();
        tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_writer(capture.clone())
                .with_ansi(false)
                .with_max_level(tracing::Level::DEBUG)
                .finish(),
        )
        .expect("the only subscriber in this binary");
        capture
    })
}

/// Start a test: serialise against the other tests (tokens restart at 1 in
/// every `ServerState`, and the log capture is shared) and clear the logs.
fn begin() -> std::sync::MutexGuard<'static, ()> {
    logs();
    let guard = env_guard();
    logs().clear();
    guard
}

/// `field=value` as a whole field, so `token=1` does not match `token=12`.
fn field(line: &str, f: &str) -> bool {
    line.split_whitespace().any(|w| w == f)
}

/// Lines at `level` containing every needle.
fn lines(level: &str, needles: &[&str]) -> Vec<String> {
    logs()
        .text()
        .lines()
        .filter(|l| l.contains(&format!(" {level} ")) && needles.iter().all(|n| l.contains(n)))
        .map(str::to_string)
        .collect()
}

/// Poll `cond` against a bounded deadline.
async fn eventually<F, Fut>(what: &str, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        if cond().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for: {what}\n{}", logs().text());
}

/// The watchdog for `token` woke, saw another end path had closed its
/// window, and exited.
async fn await_stale_watchdog(token: u64) {
    let needle = format!("token={token}");
    eventually("listen_watchdog_stale", || {
        let found = lines("DEBUG", &["listen_watchdog_stale"])
            .iter()
            .any(|l| field(l, &needle));
        async move { found }
    })
    .await;
}

// --- rig ----------------------------------------------------------------

type CallLog = Arc<Mutex<Vec<String>>>;

fn count(log: &CallLog, call: &str) -> usize {
    log.lock().unwrap().iter().filter(|c| *c == call).count()
}

/// Resolver stub answering from the generated contracts and logging each
/// call as `"METHOD /path"`. `/pause` answers with `pause_case`.
async fn spawn_resolver(pause_case: &'static str) -> (TestServer, CallLog) {
    let log: CallLog = Arc::new(Mutex::new(Vec::new()));
    let l = log.clone();
    let router = Router::new().fallback(move |method: Method, uri: Uri| {
        let log = l.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("{method} {path}"));
            let body = match path.as_str() {
                "/pause" => contract(pause_case),
                "/unpause" => contract("unpause/playing"),
                "/state" => contract("state/playing-live"),
                _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            };
            (StatusCode::OK, Json(body)).into_response()
        }
    });
    (spawn_server(router).await, log)
}

struct StubAsr(&'static str);

#[tonic::async_trait]
impl Asr for StubAsr {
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
            .add_service(AsrServer::new(StubAsr(transcript)))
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

async fn wake(app: &Router) -> Value {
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
    body_json(response).await["result"].clone()
}

fn token_of(result: &Value) -> u64 {
    result["listen_token"].as_u64().expect("listen_token")
}

async fn cancel(app: &Router, token: u64) -> StatusCode {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/cancel")
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"token":{token}}}"#)))
                .unwrap(),
        )
        .await
        .expect("listening/cancel")
        .status()
}

async fn listen(app: &Router, token: u64) -> (StatusCode, Value) {
    let boundary = "radiobox-listen-window";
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

/// Sets `OLLAMA_BASE_URL` for the test and restores it on drop.
struct OllamaEnv(Option<String>);

impl OllamaEnv {
    fn set(url: &str) -> Self {
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", url);
        OllamaEnv(previous)
    }
}

impl Drop for OllamaEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

/// BBC playing, wake-ducked through a contract-backed resolver.
async fn bbc_rig(watchdog_ms: u64, asr_url: String) -> (Arc<ServerState>, Router, CallLog) {
    let (resolver, log) = spawn_resolver("state/paused").await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.listen_watchdog_ms = watchdog_ms;
    cfg.asr_url = asr_url;
    let state = ServerState::new(cfg).expect("server state");
    state.playback.switch_provider(Provider::Bbc).await;
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    // Keep the resolver stub alive for the whole test.
    std::mem::forget(resolver);
    let app = router(state.clone());
    (state, app, log)
}

fn write_dummy_token(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let p = dir.path().join("spotify-token.json");
    std::fs::write(
        &p,
        json!({
            "refresh_token": "dummy-refresh-token",
            "client_id": "dummy-client-id",
            "obtained_at": 0,
            "scopes": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
        })
        .to_string(),
    )
    .unwrap();
    p
}

async fn spotify_mock(pause_status: u16) -> MockServer {
    let spotify = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer",
        })))
        .mount(&spotify)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(pause_status).set_body_string("pause"))
        .mount(&spotify)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&spotify)
        .await;
    spotify
}

/// Spotify owns playback; Web API at `spotify`, resolver logged.
async fn spotify_rig(
    spotify: &MockServer,
    token_dir: &tempfile::TempDir,
    asr_url: String,
) -> (Arc<ServerState>, Router, CallLog) {
    let (resolver, log) = spawn_resolver("state/paused").await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = asr_url;
    cfg.subsystems.spotify_accounts_base = spotify.uri();
    cfg.subsystems.spotify_api_base = spotify.uri();
    cfg.spotify_token_path = write_dummy_token(token_dir);
    let state = ServerState::new(cfg).expect("server state");
    state.playback.switch_provider(Provider::Spotify).await;
    state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;
    std::mem::forget(resolver);
    let app = router(state.clone());
    (state, app, log)
}

async fn spotify_requests(spotify: &MockServer, method_name: &str, p: &str) -> Vec<wiremock::Request> {
    spotify
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.method.as_str() == method_name && r.url.path() == p)
        .collect()
}

// --- tests --------------------------------------------------------------

#[tokio::test]
async fn watchdog_is_cancelled_by_listen_completion_success_and_error() {
    let _guard = begin();
    let _ollama = OllamaEnv::set("http://127.0.0.1:1");

    // Success: "thank you" is claimed by the courtesy regex (no LLM).
    let (state, app, log) = bbc_rig(150, spawn_asr_stub("thank you").await).await;
    let token = token_of(&wake(&app).await);
    let (status, body) = listen(&app, token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(count(&log, "POST /unpause"), 1, "end-of-listen via /listen");
    assert_eq!(state.conversation.current().await, None);
    // The watchdog woke, found its window already closed, and exited.
    await_stale_watchdog(token).await;
    assert!(
        lines("WARN", &["listen_watchdog_fired", &format!("token={token}")]).is_empty(),
        "watchdog must not fire after /listen completed"
    );
    assert_eq!(count(&log, "POST /unpause"), 1, "end-of-listen ran exactly once");
    assert!(matches!(state.conversation.intent().await, PlaybackIntent::Playing));

    logs().clear();

    // Error: ASR unreachable and no LLM — the turn fails.
    let (state, app, log) = bbc_rig(150, "http://127.0.0.1:1".to_string()).await;
    let token = token_of(&wake(&app).await);
    let (_status, body) = listen(&app, token).await;
    assert_ne!(body["ok"], json!(true), "the turn errors: {body}");
    assert_eq!(count(&log, "POST /unpause"), 1, "end-of-listen via the error path");
    assert_eq!(state.conversation.current().await, None);
    await_stale_watchdog(token).await;
    assert!(
        lines("WARN", &["listen_watchdog_fired", &format!("token={token}")]).is_empty(),
        "watchdog must not fire after /listen errored"
    );
    assert_eq!(count(&log, "POST /unpause"), 1, "end-of-listen ran exactly once");
}

#[tokio::test]
async fn duplicate_cancel_after_watchdog_or_completed_listen_is_a_200_no_op() {
    let _guard = begin();
    let _ollama = OllamaEnv::set("http://127.0.0.1:1");

    // Window ended by the watchdog.
    let (state, app, log) = bbc_rig(100, "http://127.0.0.1:1".to_string()).await;
    let token = token_of(&wake(&app).await);
    let s = state.clone();
    eventually("watchdog ends the window", || {
        let s = s.clone();
        async move { s.conversation.current().await.is_none() }
    })
    .await;
    eventually("watchdog resume lands", || {
        let done = count(&log, "POST /unpause") == 1;
        async move { done }
    })
    .await;
    assert_eq!(cancel(&app, token).await, StatusCode::OK);
    assert_eq!(count(&log, "POST /unpause"), 1, "no duplicate resume after watchdog");
    assert!(matches!(state.conversation.intent().await, PlaybackIntent::Playing));
    assert_eq!(state.conversation.current().await, None);

    // Window ended by a completed /listen.
    let (state, app, log) = bbc_rig(60_000, spawn_asr_stub("thank you").await).await;
    let token = token_of(&wake(&app).await);
    let (status, body) = listen(&app, token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(count(&log, "POST /unpause"), 1);
    assert_eq!(cancel(&app, token).await, StatusCode::OK);
    assert_eq!(cancel(&app, token).await, StatusCode::OK);
    assert_eq!(count(&log, "POST /unpause"), 1, "no duplicate resume after /listen");
    assert!(matches!(state.conversation.intent().await, PlaybackIntent::Playing));

    // Window ended by an earlier cancel.
    let (state, app, log) = bbc_rig(60_000, "http://127.0.0.1:1".to_string()).await;
    let token = token_of(&wake(&app).await);
    assert_eq!(cancel(&app, token).await, StatusCode::OK);
    assert_eq!(count(&log, "POST /unpause"), 1);
    assert_eq!(cancel(&app, token).await, StatusCode::OK);
    assert_eq!(count(&log, "POST /unpause"), 1, "no duplicate resume after cancel");
    assert!(matches!(state.conversation.intent().await, PlaybackIntent::Playing));
    assert_eq!(state.conversation.current().await, None);
}

#[tokio::test]
async fn non_disruptive_listen_resumes_spotify_via_web_api_not_resolver() {
    let _guard = begin();
    let _ollama = OllamaEnv::set("http://127.0.0.1:1");
    let spotify = spotify_mock(204).await;
    let token_dir = tempfile::TempDir::new().unwrap();
    let (state, app, log) = spotify_rig(&spotify, &token_dir, spawn_asr_stub("thank you").await).await;

    let result = wake(&app).await;
    assert_eq!(result["paused"], json!(true));
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    let (status, body) = listen(&app, token_of(&result)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");

    let plays = spotify_requests(&spotify, "PUT", "/v1/me/player/play").await;
    assert_eq!(plays.len(), 1, "one Web API resume");
    assert!(plays[0].body.is_empty(), "resume carries no body (existing context)");
    assert_eq!(count(&log, "POST /unpause"), 0, "resolver /unpause not called");
    assert!(matches!(state.conversation.intent().await, PlaybackIntent::Playing));
}

#[tokio::test]
async fn spotify_pause_failure_warns_and_listening_start_returns_paused_false() {
    let _guard = begin();
    let spotify = spotify_mock(503).await;
    let token_dir = tempfile::TempDir::new().unwrap();
    let (_state, app, log) = spotify_rig(&spotify, &token_dir, "http://127.0.0.1:1".to_string()).await;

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
    let body = body_json(response).await;
    assert_eq!(body["result"]["paused"], json!(false), "{body}");
    assert_eq!(body["result"]["source"], json!("spotify"), "{body}");
    assert!(body["result"]["listen_token"].as_u64().is_some());
    assert!(
        !spotify_requests(&spotify, "PUT", "/v1/me/player/pause").await.is_empty(),
        "the pause was attempted"
    );
    assert_eq!(count(&log, "POST /pause"), 0, "no resolver pause for Spotify");
    assert_eq!(
        lines("WARN", &["listening_start: spotify pause failed"]).len(),
        1,
        "{}",
        logs().text()
    );
}

#[tokio::test]
async fn stale_watchdog_for_cancelled_window_does_not_end_the_fresh_window() {
    let _guard = begin();
    let (state, app, log) = bbc_rig(300, "http://127.0.0.1:1".to_string()).await;

    // Window N, cancelled.
    let n = token_of(&wake(&app).await);
    assert_eq!(cancel(&app, n).await, StatusCode::OK);
    assert_eq!(count(&log, "POST /unpause"), 1);

    // Window N+1, held open by a turn still resolving so its own watchdog
    // defers while N's wakes.
    let n1 = token_of(&wake(&app).await);
    assert!(n1 > n);
    let epoch = state.conversation.epoch().await;
    state
        .conversation
        .begin_resolving("what's the weather", epoch)
        .await;

    await_stale_watchdog(n).await;
    assert_eq!(state.conversation.current().await, Some(n1), "current token is N+1");
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    assert_eq!(count(&log, "POST /unpause"), 1, "no end-of-listen for N+1");
    assert!(lines("WARN", &["listen_watchdog_fired", &format!("token={n}")]).is_empty());
}
