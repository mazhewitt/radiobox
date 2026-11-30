//! Shared harness for the shopping item check tests (openspec change
//! `shopping-item-check-ask-again`, unit B): real `/listen` calls against one
//! `ServerState`, a scripted ASR, a WhatsApp bridge stub that records every
//! message, a Piper stub that records every spoken line, a counting Ollama
//! stub (decider, picker and aggregator alike) and an in-process Kev stub that
//! answers p(real item) per item. Nothing here talks to a real Kev.
//!
//! Lives in a subdirectory so Cargo treats it as a module, not a test binary.
//! A test file does `mod http_common; mod shopping_item_check_common;`.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_backend::{KevSettings, RankerBackend};
use radiobox_orchestrator::ranker_bands::RankerBands;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::shopping_item_check::ShoppingItemCheckSettings;
use radiobox_orchestrator::skills::shopping_item_gate::ShoppingItemGate;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

use super::http_common::*;

/// The spoken question for a held item.
pub fn question(item: &str) -> String {
    format!("I heard '{item}'. What should I add?")
}

pub const SORRY: &str = "Sorry, I didn't catch that. Nothing was added.";

/// ASR stub returning the scripted transcripts in order, one per call.
struct ScriptedAsr {
    script: Arc<Mutex<VecDeque<String>>>,
}

#[tonic::async_trait]
impl Asr for ScriptedAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        let transcript = self
            .script
            .lock()
            .expect("script lock")
            .pop_front()
            .expect("ASR called more times than scripted");
        Ok(TonicResponse::new(TranscribeResponse {
            transcript,
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_scripted_asr(script: &[&str]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let script = Arc::new(Mutex::new(script.iter().map(|s| s.to_string()).collect()));
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(ScriptedAsr { script }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

/// Ollama stub that counts every `/api/chat` call (decider, picker,
/// aggregator alike) and answers with prose (no tool call).
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let tracked = calls.clone();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let tracked = tracked.clone();
                async move {
                    tracked.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "message": { "role": "assistant", "content": "unrelated" },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(app).await, calls)
}

/// Kev stub for the item question: p(real item) per item; an item missing
/// from `answers` gets a 500 (Kev unavailable). Records every item asked,
/// read back out of the request the orchestrator actually posted.
async fn spawn_kev(answers: &[(&str, f64)]) -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let asked: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tracked = asked.clone();
    let answers: Arc<HashMap<String, f64>> =
        Arc::new(answers.iter().map(|(k, v)| (k.to_string(), *v)).collect());
    let app = Router::new().route(
        "/v1/systemone",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            let answers = answers.clone();
            async move {
                let heard = body["state"].as_str().unwrap_or_default().to_string();
                let item = heard
                    .split_once("\"add ")
                    .and_then(|(_, rest)| rest.split_once(" to the shopping list\""))
                    .map(|(item, _)| item.to_string())
                    .unwrap_or_else(|| panic!("not an item question: {body}"));
                tracked.lock().expect("kev asked lock").push(item.clone());
                match answers.get(&item) {
                    Some(p) => Json(json!({
                        "answers": { "r": { "probabilities": {
                            "real item": p, "mishearing": 1.0 - p
                        } } }
                    }))
                    .into_response(),
                    None => (StatusCode::INTERNAL_SERVER_ERROR, "kev down").into_response(),
                }
            }
        }),
    );
    (spawn_server(app).await, asked)
}

/// Piper stub recording each spoken `text`, answering after `delay`.
async fn spawn_slow_piper(delay: Duration) -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tracked = texts.clone();
    let app = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                let text = body["text"].as_str().unwrap_or_default().to_string();
                tracked.lock().expect("spoken lock").push(text);
                tokio::time::sleep(delay).await;
                Json(json!({
                    "success": true,
                    "duration_ms": 1234,
                    "audio_out": "default",
                    "voice": "en_GB-northern_english_male-medium",
                    "chars": 18,
                }))
            }
        }),
    );
    (spawn_server(app).await, texts)
}

pub struct Opts {
    /// `RADIOBOX_SHOPPING_ITEM_CHECK`.
    pub check_on: bool,
    /// `RADIOBOX_RANKER_BACKEND=kev` (pointed at the stub); otherwise gemma.
    pub kev_backend: bool,
    pub kev: Vec<(&'static str, f64)>,
    pub script: Vec<&'static str>,
    /// The question window and the no-answer grace.
    pub window: Duration,
    pub grace: Duration,
    /// How long Piper takes to answer each `/speak` (the question included).
    pub speak_delay: Duration,
    /// How the WhatsApp bridge stub answers a send.
    pub bridge: BridgeMode,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            check_on: true,
            kev_backend: true,
            kev: Vec::new(),
            script: Vec::new(),
            window: Duration::from_secs(10),
            grace: Duration::from_secs(3),
            speak_delay: Duration::ZERO,
            bridge: BridgeMode::Success,
        }
    }
}

pub struct Harness {
    pub state: Arc<ServerState>,
    pub bridge_calls: Arc<Mutex<Vec<Value>>>,
    pub spoken: Arc<Mutex<Vec<String>>>,
    pub kev_asked: Arc<Mutex<Vec<String>>>,
    pub ollama_calls: Arc<AtomicUsize>,
    pub known_path: PathBuf,
    _dir: tempfile::TempDir,
    _servers: Vec<TestServer>,
    previous_ollama: Option<String>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        match self.previous_ollama.take() {
            Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

pub async fn harness(opts: Opts) -> Harness {
    let (ollama, ollama_calls) = spawn_counting_ollama().await;
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    harness_with_ollama(opts, ollama, ollama_calls, previous_ollama).await
}

/// [`harness`] with the caller's Ollama (already set as `OLLAMA_BASE_URL`).
pub async fn harness_with_ollama(
    opts: Opts,
    ollama: TestServer,
    ollama_calls: Arc<AtomicUsize>,
    previous_ollama: Option<String>,
) -> Harness {
    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(opts.bridge).await;
    let (satellite, _satellite_calls) = spawn_canned_satellite().await;
    let (piper, spoken) = spawn_slow_piper(opts.speak_delay).await;
    let (kev, kev_asked) = spawn_kev(&opts.kev).await;
    let dir = tempfile::tempdir().expect("tempdir");
    let known_path = dir.path().join("known-items.txt");

    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = "fam-jid@g.us".to_string();
    cfg.asr_url = spawn_scripted_asr(&opts.script).await;
    cfg.subsystems.shopping_item_check = ShoppingItemCheckSettings {
        enabled: opts.check_on,
        hold_below: 0.5,
        known_items_path: known_path.clone(),
    };
    if opts.kev_backend {
        cfg.subsystems.ranker = RankerBackend::Kev(KevSettings {
            url: kev.base_url.clone(),
            timeout: Duration::from_secs(2),
            bands: RankerBands::default(),
            temperature: 2.41,
        });
    }
    let gate = ShoppingItemGate::new(&cfg.subsystems.shopping_item_check, &cfg.subsystems.ranker)
        .with_timing(opts.window, opts.grace);
    let base = ServerState::new(cfg).expect("server state");
    let mut inner =
        Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references at this point"));
    inner.shopping_item_gate = Arc::new(gate);
    Harness {
        state: Arc::new(inner),
        bridge_calls,
        spoken,
        kev_asked,
        ollama_calls,
        known_path,
        _dir: dir,
        _servers: vec![ollama, bridge, satellite, piper, kev],
        previous_ollama,
    }
}

impl Harness {
    /// One `/listen` turn from `source` (`wakeword` or `follow_up`).
    pub async fn listen(&self, source: &str) -> Value {
        let response = router(self.state.clone())
            .oneshot(multipart_listen_request(
                "rb-item-check",
                "RIFFfakeWAVE",
                Some(source),
                None,
                None,
                None,
            ))
            .await
            .expect("listen response");
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body bytes");
        serde_json::from_slice(&body).expect("json")
    }

    /// One `/listen` turn carrying the satellite's `epoch` (minted at
    /// `/listening/start`), so a newer wake can supersede it.
    pub fn listen_request_with_epoch(source: &str, epoch: u64) -> axum::http::Request<axum::body::Body> {
        let b = "rb-item-check-epoch";
        let body = format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
             --{b}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\n{source}\r\n\
             --{b}\r\nContent-Disposition: form-data; name=\"epoch\"\r\n\r\n{epoch}\r\n--{b}--\r\n"
        );
        axum::http::Request::builder()
            .method("POST")
            .uri("/listen")
            .header("content-type", format!("multipart/form-data; boundary={b}"))
            .body(axum::body::Body::from(body))
            .expect("listen request")
    }

    /// The message text of every WhatsApp send, in order.
    pub fn sent(&self) -> Vec<String> {
        self.bridge_calls
            .lock()
            .expect("bridge calls")
            .iter()
            .map(|c| c["message"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    pub fn spoken(&self) -> Vec<String> {
        self.spoken.lock().expect("spoken").clone()
    }

    pub fn kev_asked(&self) -> Vec<String> {
        self.kev_asked.lock().expect("kev asked").clone()
    }

    /// The items saved to the known-items state file.
    pub fn saved_known(&self) -> Vec<String> {
        std::fs::read_to_string(&self.known_path)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Wait until `n` messages were sent, or `within` passes.
    pub async fn wait_for_sends(&self, n: usize, within: Duration) -> Vec<String> {
        self.wait_until(within, || self.sent().len() >= n).await;
        self.sent()
    }

    /// Wait until the no-answer send has run to its end (sent, failed, or
    /// found nothing to send) `n` times; panics after `within`.
    pub async fn wait_for_no_answer_runs(&self, n: u64, within: Duration) {
        let done = self
            .wait_until(within, || self.state.shopping_item_gate.no_answer_runs() >= n)
            .await;
        assert!(done, "the no-answer send never ran within {within:?}");
    }

    /// Poll `cond` every 20 ms until it holds (`true`) or `within` passes.
    pub async fn wait_until(&self, within: Duration, cond: impl Fn() -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            if cond() {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The question's window is still open and listening.
    pub async fn still_listening(&self, body: &Value) {
        assert_eq!(body["result"]["expecting_followup"], json!(true), "body: {body}");
        let pending = self.state.conversation.pending().await.expect("window open");
        assert_eq!(
            pending.kind,
            radiobox_orchestrator::conversation::ClarificationKind::ShoppingItem
        );
        assert!(self.state.shopping_item_gate.held().is_some(), "still held");
    }
}

/// A window no test request can race (tens of seconds).
pub const LONG: Duration = Duration::from_secs(60);
/// A short window for the tests that wait for the no-answer send.
pub const SHORT: Duration = Duration::from_millis(200);
/// How long a test polls for something that must happen.
pub const POLL: Duration = Duration::from_secs(15);
