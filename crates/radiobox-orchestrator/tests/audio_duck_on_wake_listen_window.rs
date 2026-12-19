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

/// The watchdog ends a window on its own task: the resume call reaches the
/// resolver before the intent is set back to `Playing`, so a test that has
/// just seen the call must wait for the state, not read it at once.
async fn intent_returns_to_playing(state: &Arc<ServerState>) {
    eventually("intent back to Playing", || {
        let state = state.clone();
        async move { matches!(state.conversation.intent().await, PlaybackIntent::Playing) }
    })
    .await;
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
    spotify_rig_with(spotify, token_dir, asr_url, test_config().listen_watchdog_ms).await
}

async fn spotify_rig_with(
    spotify: &MockServer,
    token_dir: &tempfile::TempDir,
    asr_url: String,
    watchdog_ms: u64,
) -> (Arc<ServerState>, Router, CallLog) {
    let (resolver, log) = spawn_resolver("state/paused").await;
    let mut cfg = test_config();
    cfg.listen_watchdog_ms = watchdog_ms;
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

// spec: audio-duck-on-wake/watchdog-is-cancelled-by-listen-completion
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

    // Error: ASR unreachable and no LLM — the turn fails. The watchdog budget
    // must outlast the ASR client's Unavailable retry (250 ms backoff plus a
    // second connect attempt), or the watchdog fires mid-listen. Production
    // runs with a 20 s watchdog, so this only widens the test's margin.
    let (state, app, log) = bbc_rig(5_000, "http://127.0.0.1:1".to_string()).await;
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

// spec: audio-duck-on-wake/duplicate-cancel-for-the-same-listen-window-is-idempotent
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
    intent_returns_to_playing(&state).await;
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

// spec: audio-duck-on-wake/implicit-resume-resumes-spotify-when-provider-is-spotify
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

// spec: audio-duck-on-wake/spotify-pause-failure-does-not-fail-listening-start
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

// spec: audio-duck-on-wake/stale-watchdog-token-does-not-end-a-fresh-listen-window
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

// --- wake pauses playback, watchdog backstop ------------------------------

// spec: audio-duck-on-wake/wake-detection-pauses-active-playback-before-capture
#[tokio::test]
async fn wake_while_bbc_plays_pauses_via_the_resolver_and_answers_paused_true() {
    let _guard = begin();
    let (state, app, log) = bbc_rig(60_000, "http://127.0.0.1:1".to_string()).await;

    let result = wake(&app).await;
    assert_eq!(count(&log, "POST /pause"), 1, "the pause is forwarded to the resolver");
    assert_eq!(result["paused"], json!(true), "{result}");
    assert_eq!(result["state"], json!("paused"), "{result}");
    assert!(result.get("source").is_none(), "BBC pause has no spotify source: {result}");
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
}

// spec: audio-duck-on-wake/watchdog-fires-when-satellite-never-posts-listen-or-listening-cancel
#[tokio::test]
async fn watchdog_fires_for_an_abandoned_spotify_window_resumes_via_web_api_and_warns() {
    let _guard = begin();
    let spotify = spotify_mock(204).await;
    let token_dir = tempfile::TempDir::new().unwrap();
    let (state, app, log) =
        spotify_rig_with(&spotify, &token_dir, "http://127.0.0.1:1".to_string(), 100).await;

    let token = token_of(&wake(&app).await);
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    // Neither /listen nor /listening/cancel is ever sent.
    let needle = format!("token={token}");
    eventually("listen_watchdog_fired at WARN", || {
        let found = lines("WARN", &["listen_watchdog_fired"])
            .iter()
            .any(|l| field(l, &needle));
        async move { found }
    })
    .await;
    let spotify = &spotify;
    eventually("Spotify resume lands", || async move {
        spotify_requests(spotify, "PUT", "/v1/me/player/play").await.len() == 1
    })
    .await;
    assert_eq!(count(&log, "POST /unpause"), 0, "no resolver resume for Spotify");
    assert_eq!(state.conversation.current().await, None, "the window ended");
    let s2 = state.clone();
    eventually("intent back to Playing", || {
        let s2 = s2.clone();
        async move { matches!(s2.conversation.intent().await, PlaybackIntent::Playing) }
    })
    .await;
}

struct ScriptedAsr(Arc<Mutex<std::collections::VecDeque<&'static str>>>);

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
            .expect("ASR called more times than scripted");
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_scripted_asr(script: &[&'static str]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let script = Arc::new(Mutex::new(script.iter().copied().collect()));
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(ScriptedAsr(script)))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

/// A `/listen` as the satellite sends it: the wake's token and epoch echoed.
async fn listen_from(app: &Router, token: u64, epoch: u64, source: &str) -> Value {
    let boundary = "radiobox-watchdog-window";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\n{source}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"listen_token\"\r\n\r\n{token}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"epoch\"\r\n\r\n{epoch}\r\n\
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
    body_json(response).await
}

fn deferred(token: u64, why: &str) -> bool {
    let needle = format!("token={token}");
    lines("DEBUG", &["listen_watchdog_deferred", why])
        .iter()
        .any(|l| field(l, &needle))
}

/// Ollama stub for a turn whose first LLM call is cold: the first
/// `/api/chat` blocks until `release` is sent, every later call answers at
/// once. The picker routes everything to `bbc`, bbc's scoped extraction
/// (the call with tools) yields no tool, which is bbc's clarify-on-failure
/// trigger, and the follow-up decider says `unrelated`. Each call's last
/// user message is recorded.
struct GatedOllama {
    server: TestServer,
    entered: Arc<std::sync::atomic::AtomicUsize>,
    release: tokio::sync::watch::Sender<bool>,
    users: CallLog,
}

impl GatedOllama {
    fn entered(&self) -> usize {
        self.entered.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn users(&self) -> Vec<String> {
        self.users.lock().unwrap().clone()
    }
}

async fn spawn_gated_ollama() -> GatedOllama {
    fn user_text(body: &Value) -> String {
        body["messages"]
            .as_array()
            .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string()
    }
    let entered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (release, released) = tokio::sync::watch::channel(false);
    let users: CallLog = Arc::new(Mutex::new(Vec::new()));
    let (e, u) = (entered.clone(), users.clone());
    let app = Router::new()
        .route(
            "/api/tags",
            axum::routing::get(|| async { Json(json!({ "models": [] })) }),
        )
        .route(
            "/api/chat",
            axum::routing::post(move |Json(body): Json<Value>| {
                let (e, u, mut released) = (e.clone(), u.clone(), released.clone());
                async move {
                    u.lock().unwrap().push(user_text(&body));
                    if e.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                        released.wait_for(|r| *r).await.expect("release sender alive");
                    }
                    let content = if body.get("tools").is_some() {
                        "I'm not sure what you mean."
                    } else if body.to_string().contains("unrelated — the reply is none of the above") {
                        "unrelated"
                    } else {
                        "bbc"
                    };
                    Json(json!({
                        "message": { "role": "assistant", "content": content },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    GatedOllama {
        server: spawn_server(app).await,
        entered,
        release,
        users,
    }
}

/// BBC playing and wake-ducked, a 100 ms watchdog, the skill picker on.
async fn slow_turn_rig(asr_url: String) -> (Arc<ServerState>, Router, CallLog) {
    let (resolver, log) = spawn_resolver("state/paused").await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.listen_watchdog_ms = 100;
    cfg.skill_picker_enabled = true;
    cfg.asr_url = asr_url;
    let state = ServerState::new(cfg).expect("server state");
    state.playback.switch_provider(Provider::Bbc).await;
    state.conversation.note_provider_playing(Provider::Bbc).await;
    std::mem::forget(resolver);
    let app = router(state.clone());
    (state, app, log)
}

/// Wake, then a `/listen` turn whose cold LLM call outlasts the watchdog
/// period: assert the watchdog defers while that turn is in flight, then
/// let it resolve into bbc's clarify prompt, which opens a no-wake
/// follow-up window. Returns the token and the window's deadline.
async fn slow_turn_opens_a_window(
    state: &Arc<ServerState>,
    app: &Router,
    log: &CallLog,
    ollama: &GatedOllama,
) -> (u64, u64, std::time::Instant) {
    let woke = wake(app).await;
    let (token, epoch) = (token_of(&woke), woke["epoch"].as_u64().expect("epoch"));
    let turn = tokio::spawn({
        let app = app.clone();
        async move { listen_from(&app, token, epoch, "wakeword").await }
    });
    eventually("the turn is in its LLM call", || {
        let n = ollama.entered();
        async move { n >= 1 }
    })
    .await;
    eventually("deferred while resolving", || {
        let d = deferred(token, "still resolving");
        async move { d }
    })
    .await;
    assert!(!turn.is_finished(), "the /listen turn is still resolving");
    assert_eq!(count(log, "POST /unpause"), 0, "no end-of-listen while resolving");
    assert!(lines("WARN", &["listen_watchdog_fired"]).is_empty());
    assert_eq!(state.conversation.current().await, Some(token));

    ollama.release.send(true).unwrap();
    let first = turn.await.expect("listen task");
    assert_eq!(first["result"]["expecting_followup"], json!(true), "{first}");
    assert!(state.conversation.is_awaiting_follow_up().await);
    let deadline = state.conversation.deadline().await.expect("window deadline");
    assert!(
        deadline > std::time::Instant::now() + Duration::from_millis(100),
        "the window's deadline lies beyond the watchdog period"
    );
    (token, epoch, deadline)
}

// spec: audio-duck-on-wake/watchdog-defers-to-a-live-follow-up-window
#[tokio::test]
async fn watchdog_defers_through_a_slow_turn_and_its_follow_up_so_the_reply_is_the_answer() {
    let _guard = begin();
    let ollama = spawn_gated_ollama().await;
    let _ollama = OllamaEnv::set(&ollama.server.base_url);
    let asr = spawn_scripted_asr(&["hey jarvis, find me something nice to hear", "the archers"]).await;
    let (state, app, log) = slow_turn_rig(asr).await;

    let (token, epoch, deadline) = slow_turn_opens_a_window(&state, &app, &log, &ollama).await;
    logs().clear();
    eventually("deferred while the window is live", || {
        let d = deferred(token, "follow-up window live");
        async move { d }
    })
    .await;
    assert_eq!(count(&log, "POST /unpause"), 0, "no end-of-listen while the window is live");
    assert!(lines("WARN", &["listen_watchdog_fired"]).is_empty());
    assert_eq!(state.conversation.current().await, Some(token));

    // The reply arrives within the deadline while the window is still open,
    // so it is routed as the ANSWER to "what would you like to play?": bbc
    // re-enters with it framed as "play the archers". A fresh utterance
    // would only ever reach the LLM as "the archers".
    assert!(state.conversation.is_awaiting_follow_up().await, "window still open");
    assert!(std::time::Instant::now() < deadline);
    listen_from(&app, token, epoch, "follow_up").await;
    let users = ollama.users();
    assert!(
        users.iter().any(|u| u.contains("play the archers")),
        "the reply was routed as the answer: {users:?}"
    );
    assert!(lines("WARN", &["listen_watchdog_fired"]).is_empty());
}

// spec: audio-duck-on-wake/watchdog-defers-to-a-live-follow-up-window
#[tokio::test]
async fn watchdog_reaps_an_unanswered_follow_up_window_after_its_deadline_plus_grace() {
    let _guard = begin();
    let ollama = spawn_gated_ollama().await;
    let _ollama = OllamaEnv::set(&ollama.server.base_url);
    let asr = spawn_scripted_asr(&["hey jarvis, find me something nice to hear"]).await;
    let (state, app, log) = slow_turn_rig(asr).await;

    let (token, _epoch, deadline) = slow_turn_opens_a_window(&state, &app, &log, &ollama).await;

    // No cancel, capture or new wake. The watchdog must not fire before the
    // window's deadline plus its grace (2 s outside the crate's unit tests).
    let needle = format!("token={token}");
    let fired = || {
        lines("WARN", &["listen_watchdog_fired"])
            .iter()
            .any(|l| field(l, &needle))
    };
    let not_before = deadline + Duration::from_secs(2);
    while std::time::Instant::now() < not_before {
        assert!(!fired(), "the watchdog fired before deadline + grace");
        assert_eq!(count(&log, "POST /unpause"), 0, "the duck is held until deadline + grace");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    eventually("listen_watchdog_fired", || {
        let f = fired();
        async move { f }
    })
    .await;
    eventually("end-of-listen resumes", || {
        let done = count(&log, "POST /unpause") == 1;
        async move { done }
    })
    .await;
    assert!(!state.conversation.is_awaiting_follow_up().await);
    assert_eq!(state.conversation.current().await, None);
    intent_returns_to_playing(&state).await;
}

// --- a superseded turn's ending --------------------------------------------

// spec: audio-duck-on-wake/a-superseded-turn-that-fails-does-not-end-the-newer-listen-window
#[tokio::test]
async fn superseded_turn_that_fails_does_not_end_the_newer_window_or_resume() {
    // Pi, 2026-11-23 18:54: a no-route turn was still speaking when a second
    // wake opened a newer window. The first turn's ending closed that newer
    // window and resumed Spotify under the turn in flight.
    let _guard = begin();
    let _ollama = OllamaEnv::set("http://127.0.0.1:1");
    // Two ways for the first turn to fail: ASR unreachable (it never reaches
    // the router), and a transcript no skill claims with the LLM unreachable
    // (it fails in the router, through the error finalizer).
    let asr_urls = [
        "http://127.0.0.1:1".to_string(),
        spawn_asr_stub("fold him up").await,
    ];
    for asr_url in asr_urls {
        let (state, app, log) = bbc_rig(5_000, asr_url.clone()).await;
        let first = token_of(&wake(&app).await);
        // Barge-in: a second wake opens a newer window before the first turn ends.
        let second = token_of(&wake(&app).await);
        assert!(second > first);

        let (_status, body) = listen(&app, first).await;
        assert_ne!(body["ok"], json!(true), "the superseded turn fails ({asr_url}): {body}");

        assert_eq!(
            state.conversation.current().await,
            Some(second),
            "the newer window is still open ({asr_url}): {body}"
        );
        assert!(matches!(
            state.conversation.intent().await,
            PlaybackIntent::ListenDucked { .. }
        ));
        assert_eq!(
            count(&log, "POST /unpause"),
            0,
            "the superseded turn must not resume playback under the newer turn ({asr_url})"
        );

        // The newer window still ends, and resumes, in its own right.
        assert_eq!(cancel(&app, second).await, StatusCode::OK);
        assert_eq!(count(&log, "POST /unpause"), 1);
    }
}

// spec: audio-duck-on-wake/a-superseded-turn-that-fails-does-not-end-the-newer-listen-window
#[tokio::test]
async fn superseded_no_route_turn_does_not_end_the_newer_window_or_resume() {
    // The 2026-11-23 turn itself: "fold him up" reached the router, the LLM
    // answered in prose with no tool call, and the turn ended as a no-route
    // (the teaching reply), not through the error finalizer.
    let _guard = begin();
    let ollama = spawn_prose_ollama_stub().await;
    let _ollama_env = OllamaEnv::set(&ollama.base_url);
    let (state, app, log) = bbc_rig(5_000, spawn_asr_stub("fold him up").await).await;
    let first = token_of(&wake(&app).await);
    // Barge-in: a second wake opens a newer window before the first turn ends.
    let second = token_of(&wake(&app).await);
    assert!(second > first);

    let (status, body) = listen(&app, first).await;
    // A no-route is a graceful non-event: 200, `no_speech`, no error body.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["state"], json!("no_speech"), "{body}");
    assert_eq!(body["error"], Value::Null, "{body}");

    assert_eq!(
        state.conversation.current().await,
        Some(second),
        "the newer window is still open: {body}"
    );
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    assert_eq!(
        count(&log, "POST /unpause"),
        0,
        "the superseded no-route turn must not resume playback under the newer turn"
    );

    // The newer window still ends, and resumes, in its own right.
    assert_eq!(cancel(&app, second).await, StatusCode::OK);
    assert_eq!(count(&log, "POST /unpause"), 1);
}
