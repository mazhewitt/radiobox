//! `audio-duck-on-wake`: a failed end-of-listen resume never changes the
//! `/listen` response.
//!
//! Own test binary because it installs the process-global tracing
//! subscriber to capture the WARN line.
//!
//! The same non-disruptive turn ("thank you", claimed by the courtesy
//! regex, so no LLM) runs after a wake duck three times: once with a
//! healthy resolver (the baseline), once with the resolver's `/unpause`
//! answering 503 (BBC owns playback), and once with Spotify owning
//! playback and the Spotify Web API (a wiremock) pausing fine but
//! answering the resume with 503.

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
    fn take(&self) -> String {
        let mut buf = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let text = String::from_utf8_lossy(&buf).into_owned();
        buf.clear();
        text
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

fn warn_lines(logs: &str, needle: &str) -> Vec<String> {
    logs.lines()
        .filter(|l| l.contains(" WARN ") && l.contains(needle))
        .map(str::to_string)
        .collect()
}

// --- rig ----------------------------------------------------------------

/// Resolver stub answering from the generated contracts and logging each
/// call as `"METHOD /path"`; `/unpause` answers 503 when `unpause_fails`.
async fn spawn_resolver(unpause_fails: bool) -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let router = Router::new().fallback(move |method: Method, uri: Uri| {
        let log = l.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("{method} {path}"));
            let body = match path.as_str() {
                "/unpause" if unpause_fails => {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(contract("errors/upstream_bad")),
                    )
                        .into_response()
                }
                "/pause" => contract("state/paused"),
                "/unpause" => contract("unpause/playing"),
                "/state" => contract("state/playing-live"),
                _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            };
            (StatusCode::OK, Json(body)).into_response()
        }
    });
    (spawn_server(router).await, log)
}

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: "thank you".to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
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
    let boundary = "radiobox-resume-failure";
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

/// Per-turn values (ids, timings) that differ between any two turns.
fn stable(mut body: Value) -> Value {
    fn scrub(v: &mut Value) {
        match v {
            Value::Object(map) => {
                for (k, child) in map.iter_mut() {
                    if k.contains("turn_id")
                        || k.contains("_ms")
                        || k.contains("timing")
                        || k.contains("latency")
                    {
                        *child = Value::Null;
                    } else {
                        scrub(child);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(scrub),
            _ => {}
        }
    }
    scrub(&mut body);
    body
}

struct Turn {
    status: StatusCode,
    body: Value,
    resolver_calls: Vec<String>,
}

/// Spotify accounts + Web API mock: token refresh and pause succeed, the
/// resume (`PUT /v1/me/player/play`) answers 503.
async fn spawn_spotify_failing_resume() -> MockServer {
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
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&spotify)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .expect(1)
        .mount(&spotify)
        .await;
    spotify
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

/// Wake-duck `provider`'s playback, then run the "thank you" turn.
async fn ducked_turn(provider: Provider, unpause_fails: bool) -> Turn {
    let (resolver, log) = spawn_resolver(unpause_fails).await;
    let mut cfg = test_config();
    let token_dir = tempfile::TempDir::new().unwrap();
    let mut spotify = None;
    if provider == Provider::Spotify {
        let mock = spawn_spotify_failing_resume().await;
        cfg.subsystems.spotify_accounts_base = mock.uri();
        cfg.subsystems.spotify_api_base = mock.uri();
        spotify = Some(mock);
        cfg.spotify_token_path = write_dummy_token(&token_dir);
    }
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = spawn_asr_stub().await;
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    // What the librespot `playing` event (or a BBC play) records.
    state.playback.switch_provider(provider).await;
    state.conversation.note_provider_playing(provider).await;
    let token = wake(&app).await;
    let (status, body) = listen(&app, token).await;
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");
    let resolver_calls = log.lock().unwrap().clone();
    if let Some(spotify) = spotify {
        // The pause and the attempted resume both reached the Web API.
        spotify.verify().await;
    }
    Turn {
        status,
        body,
        resolver_calls,
    }
}

// --- test ---------------------------------------------------------------

// spec: audio-duck-on-wake/resume-failure-does-not-change-listen-response
#[tokio::test]
async fn failed_end_of_listen_resume_warns_and_leaves_the_listen_response_unchanged() {
    let logs = Capture::default();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .finish(),
    )
    .expect("the only subscriber in this binary");
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    // Baseline: the resume succeeds.
    let baseline = ducked_turn(Provider::Bbc, false).await;
    assert_eq!(baseline.status, StatusCode::OK, "{}", baseline.body);
    assert_eq!(baseline.body["ok"], json!(true), "{}", baseline.body);
    assert_eq!(baseline.body["tool"], json!("courtesy"), "{}", baseline.body);
    assert!(
        baseline.resolver_calls.contains(&"POST /unpause".to_string()),
        "baseline resumes at end-of-listen: {:?}",
        baseline.resolver_calls
    );
    let baseline_logs = logs.take();
    assert!(
        warn_lines(&baseline_logs, "implicit unpause").is_empty(),
        "no resume warning when the resume works:\n{baseline_logs}"
    );

    // BBC: the resolver's /unpause answers 503.
    let bbc = ducked_turn(Provider::Bbc, true).await;
    let bbc_logs = logs.take();
    assert!(
        bbc.resolver_calls.contains(&"POST /unpause".to_string()),
        "end-of-listen attempted the resume: {:?}",
        bbc.resolver_calls
    );
    assert_eq!(
        warn_lines(&bbc_logs, "implicit unpause failed; audio may remain paused").len(),
        1,
        "one WARN for the failed resolver resume:\n{bbc_logs}"
    );
    assert_eq!(bbc.status, baseline.status, "status unchanged");
    assert_eq!(bbc.body["ok"], json!(true), "{}", bbc.body);
    assert_eq!(stable(bbc.body.clone()), stable(baseline.body.clone()), "body unchanged");
    assert!(
        !bbc.resolver_calls.iter().any(|c| c == "POST /play"),
        "nothing retries playback; audio stays paused: {:?}",
        bbc.resolver_calls
    );

    // Spotify: the Web API resume answers 503.
    let spotify = ducked_turn(Provider::Spotify, false).await;
    let spotify_logs = logs.take();
    assert_eq!(
        warn_lines(&spotify_logs, "implicit unpause (spotify) failed; audio may remain paused")
            .len(),
        1,
        "one WARN for the failed Spotify resume:\n{spotify_logs}"
    );
    assert!(
        !spotify
            .resolver_calls
            .iter()
            .any(|c| c == "POST /unpause" || c == "POST /play"),
        "a Spotify resume failure is not papered over via the resolver: {:?}",
        spotify.resolver_calls
    );
    assert_eq!(spotify.status, baseline.status, "status unchanged");
    assert_eq!(spotify.body["ok"], json!(true), "{}", spotify.body);
    assert_eq!(
        stable(spotify.body.clone()),
        stable(baseline.body.clone()),
        "body unchanged"
    );

    match previous {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
}
