//! Shared helpers for the Kev-backend on-demand tests (openspec change
//! `kev-ranker`): the recorded fixture rows, an in-process Kev stub, a counting
//! Ollama stub, a contract-shaped resolver and one turn on any surface.
//!
//! Lives in a subdirectory so Cargo treats it as a module, not a test binary.
//! A test file does `mod mcp_contract_common; mod kev_common;`.
#![allow(dead_code)]

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::mcp_contract_common::{json_post, multipart_listen, spawn_server, EnvGuard, TestServer};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_backend::{KevSettings, RankerBackend};
use radiobox_orchestrator::ranker_bands::RankerBands;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;

// ── Fixture rows ──────────────────────────────────────────────────────────────

/// One recorded Kev call. Never edited; a variation is made in code.
pub fn fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../radiobox-voice/tests/fixtures/kev-ranker")
        .join(format!("{name}.json"));
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    serde_json::from_str(&raw).expect("fixture JSON")
}

/// "more or less": Kev chose "More or Less: Behind the Stats" at p 0.5515, the
/// ask band.
pub const MID_BAND: &str = "case10-order2";
/// "pm": Kev chose "PM" at p 0.855, the play band.
pub const PLAY_BAND: &str = "case00-order0";
/// "nioni.": Kev chose `none` at p 0.789.
pub const NONE_ROW: &str = "case09-order0";

pub fn titles(row: &Value) -> Vec<String> {
    row["candidates"]
        .as_array()
        .expect("candidates")
        .iter()
        .map(|t| t.as_str().expect("title").to_string())
        .collect()
}

pub fn pid(i: usize) -> String {
    format!("kev0000{i}")
}

/// The row's candidates as a `/resolve/candidates` body (contract-shaped),
/// scored in the row's order so the ranker sees them in that order. Scores
/// stay under `HIGH_CONFIDENCE` so nothing deterministic-clears.
pub fn resolver_body(row: &Value, scores: &[f64]) -> Value {
    let basic = contract("resolve-candidates/basic");
    let template = basic["candidates"][0].clone();
    let candidates: Vec<Value> = titles(row)
        .iter()
        .zip(scores)
        .enumerate()
        .map(|(i, (title, score))| {
            template
                .clone()
                .with_field("programme_id", json!(pid(i)))
                .with_field("title", json!(title))
                .with_field("score", json!(score))
        })
        .collect();
    basic
        .with_field("query", row["query"].clone())
        .with_field("candidates", json!(candidates))
}

pub const PLAUSIBLE: [f64; 4] = [0.8, 0.7, 0.6, 0.5];
pub const IMPLAUSIBLE: [f64; 4] = [0.3, 0.2, 0.1, 0.05];

// ── Stubs ─────────────────────────────────────────────────────────────────────

pub enum KevReply {
    /// Serve this body with 200.
    Body(Value),
    /// Serve these bytes with 200 (a body that is not Kev's JSON).
    Raw(&'static str),
    /// Nothing listens on the port.
    Unreachable,
}

/// A Kev stub on `/v1/systemone`, counting requests.
pub async fn spawn_kev(reply: KevReply) -> (String, Arc<AtomicUsize>, Option<TestServer>) {
    let (url, calls, _requests, server) = spawn_kev_recording(reply).await;
    (url, calls, server)
}

/// [`spawn_kev`], also recording each request body as posted.
pub async fn spawn_kev_recording(
    reply: KevReply,
) -> (
    String,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<String>>>,
    Option<TestServer>,
) {
    let calls = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (body, raw) = match reply {
        KevReply::Unreachable => {
            return ("http://127.0.0.1:1".to_string(), calls, requests, None);
        }
        KevReply::Body(body) => (Some(body), None),
        KevReply::Raw(raw) => (None, Some(raw)),
    };
    let seen = calls.clone();
    let sink = requests.clone();
    let app = Router::new().route(
        "/v1/systemone",
        post(move |posted: String| {
            let seen = seen.clone();
            let sink = sink.clone();
            let body = body.clone();
            async move {
                seen.fetch_add(1, Ordering::SeqCst);
                sink.lock().unwrap().push(posted);
                match (body, raw) {
                    (Some(body), _) => Json(body).into_response(),
                    (None, raw) => (StatusCode::OK, raw.unwrap_or_default()).into_response(),
                }
            }
        }),
    );
    let server = spawn_server(app).await;
    (server.base_url.clone(), calls, requests, Some(server))
}

/// The Gemma ranker's system prompt (`radiobox_voice::ranker`), which marks a
/// ranking request among the other `/api/chat` calls.
pub const GEMMA_RANKER_MARKER: &str = "numbered list of BBC programme titles";

/// An Ollama stub that counts Gemma ranking requests. It answers them with a
/// pick of index 0, so a Gemma call that slipped through would also play.
/// Every other chat (the follow-up decider, the scoped extraction) is answered
/// by `other`.
pub async fn spawn_ollama(
    other: impl Fn(&Value) -> Value + Clone + Send + Sync + 'static,
) -> (TestServer, Arc<AtomicUsize>) {
    let ranking = Arc::new(AtomicUsize::new(0));
    let seen = ranking.clone();
    let app = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen.clone();
                let other = other.clone();
                async move {
                    if body.to_string().contains(GEMMA_RANKER_MARKER) {
                        seen.fetch_add(1, Ordering::SeqCst);
                        return Json(json!({
                            "message": {"role": "assistant", "content": "{\"index\": 0}"},
                            "done": true
                        }));
                    }
                    Json(other(&body))
                }
            }),
        );
    (spawn_server(app).await, ranking)
}

pub fn no_other_chat(_: &Value) -> Value {
    json!({ "message": {"role": "assistant", "content": ""}, "done": true })
}

/// Resolver: the row's candidates, idle state, and play routes that record
/// the programme ids they were asked to play.
pub async fn spawn_resolver(candidates: Value) -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(candidates))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    for route in ["/play/chosen", "/play", "/resolve/chosen"] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
            )
            .mount(&resolver)
            .await;
    }
    resolver
}

/// The programme ids the resolver was asked to play.
pub async fn played(resolver: &MockServer) -> Vec<String> {
    let requests: Vec<Request> = resolver.received_requests().await.unwrap_or_default();
    requests
        .iter()
        .filter(|r| ["/play/chosen", "/play", "/resolve/chosen"].contains(&r.url.path()))
        .map(|r| {
            let body: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            body["programme_id"]
                .as_str()
                .or_else(|| body["name"].as_str())
                .unwrap_or("?")
                .to_string()
        })
        .collect()
}

pub struct StubAsr {
    pub transcript: &'static str,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

pub async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

#[derive(Clone, Default)]
pub struct Captured(pub Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

// ── One turn ──────────────────────────────────────────────────────────────────

/// Which surface the turn arrives on.
#[derive(Clone, Copy, Debug)]
pub enum Surface {
    Listen,
    Say,
    Mcp,
}

pub struct Turn {
    pub status: StatusCode,
    pub body: Value,
    pub state: Arc<ServerState>,
    pub played: Vec<String>,
    pub kev_calls: usize,
    pub gemma_calls: usize,
    pub logs: String,
    /// Kev request bodies as posted.
    pub kev_requests: Vec<String>,
}

pub fn kev_config(url: &str) -> RankerBackend {
    RankerBackend::Kev(KevSettings {
        url: url.to_string(),
        timeout: Duration::from_millis(1000),
        bands: RankerBands::default(),
        temperature: 2.41,
    })
}

pub async fn base_config(resolver: &MockServer, ollama: &TestServer, asr: &'static str) -> Config {
    let mut cfg = Config {
        resolver_url: resolver.uri(),
        dry_run: false,
        tts_url: "http://127.0.0.1:1".to_string(),
        tts_enabled: false,
        satellite_url: "http://127.0.0.1:1".to_string(),
        asr_url: spawn_asr_stub(asr).await,
        asr_timeout_ms: 2_000,
        ..Config::test_default()
    };
    cfg.subsystems.on_demand_ranking = true;
    cfg.subsystems.ollama_base_url = ollama.base_url.clone();
    cfg
}

/// Run one on-demand turn with the Kev backend. The caller holds the env lock.
pub async fn kev_turn(surface: Surface, candidates: Value, kev: KevReply) -> Turn {
    turn_with(surface, candidates, Some(kev)).await
}

/// `kev: None` runs the turn on the default (Gemma) backend.
pub async fn turn_with(surface: Surface, candidates: Value, kev: Option<KevReply>) -> Turn {
    turn_for(surface, "the news", candidates, kev).await
}

/// [`turn_with`] for the request "play {name}" (the `/listen` transcript is
/// always "play the news").
pub async fn turn_for(
    surface: Surface,
    name: &str,
    candidates: Value,
    kev: Option<KevReply>,
) -> Turn {
    let resolver = spawn_resolver(candidates).await;
    let (ollama, gemma_calls) = spawn_ollama(no_other_chat).await;
    // The Gemma ranker reads `OLLAMA_BASE_URL` per call: point it at the
    // counting stub, so a Gemma call on this path cannot go unseen.
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let kev_backend = kev.is_some();
    let (kev_url, kev_calls, kev_requests, _kev_server) =
        spawn_kev_recording(kev.unwrap_or(KevReply::Unreachable)).await;

    let mut cfg = base_config(&resolver, &ollama, "play the news").await;
    if kev_backend {
        cfg.subsystems.ranker = kev_config(&kev_url);
    }
    let state = ServerState::new(cfg).expect("server state");

    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    // `#[tokio::test]` is current-thread: the orchestrator task logs here.
    let sub_guard = tracing::subscriber::set_default(subscriber);
    let orchestrator = spawn_server(router(state.clone())).await;
    let (status, body) = match surface {
        Surface::Listen => multipart_listen(&orchestrator.base_url, b"RIFFfakeWAVE").await,
        Surface::Say => {
            json_post(
                &orchestrator.base_url,
                "/say",
                json!({ "text": format!("play {name}") }),
            )
            .await
        }
        Surface::Mcp => {
            json_post(
                &orchestrator.base_url,
                "/mcp/tools/play_audio",
                json!({ "name": name, "heard_text": format!("play {name}") }),
            )
            .await
        }
    };
    drop(sub_guard);
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();

    let requests = kev_requests.lock().unwrap().clone();
    Turn {
        status,
        body,
        state,
        played: played(&resolver).await,
        kev_calls: kev_calls.load(Ordering::SeqCst),
        gemma_calls: gemma_calls.load(Ordering::SeqCst),
        logs,
        kev_requests: requests,
    }
}

pub fn rank_line<'a>(logs: &'a str, rank_path: &str) -> &'a str {
    logs.lines()
        .find(|l| l.contains("on-demand ranked") && l.contains(rank_path))
        .unwrap_or_else(|| panic!("no on-demand ranked line with {rank_path} in: {logs}"))
}

#[track_caller]
pub fn assert_refused(turn: &Turn) {
    assert!(
        turn.played.is_empty(),
        "played {:?}: {}",
        turn.played,
        turn.body
    );
    assert_eq!(
        turn.body["error"]["kind"].as_str(),
        Some("unknown_entity"),
        "status {}: {}",
        turn.status,
        turn.body
    );
}

#[track_caller]
pub fn assert_no_gemma(turn: &Turn) {
    assert_eq!(
        turn.gemma_calls, 0,
        "the Kev backend must never call the Gemma ranker (design D6)"
    );
}
