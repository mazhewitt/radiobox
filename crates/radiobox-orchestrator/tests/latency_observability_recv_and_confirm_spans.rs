//! `latency-observability`: the outer `orch.recv` span of a /listen turn
//! (wall time, `route_path`, `skill`, `via`) and the `orch.tts.confirm` span
//! of the optimistic live-station Play flow (same turn as `orch.resolve`,
//! overlapping it, timing the whole confirmation dispatch: canned WAV,
//! canned fallback to Piper, or Piper alone).
//!
//! Its own test binary on purpose: span capture is a thread-local hook, and
//! span-capture tests flake when they share a binary with siblings. Every test
//! drives the router on a current_thread runtime so the spans land on the
//! capturing thread.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_common::TURN_ID_HEADER;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use uuid::Uuid;

// ── helpers ──────────────────────────────────────────────────────────────────

/// How long each stubbed dependency takes to answer, so a span that wraps it
/// has a lower bound on `dur_ms`.
const STUB_DELAY_MS: u64 = 150;

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

async fn delay() {
    tokio::time::sleep(Duration::from_millis(STUB_DELAY_MS)).await;
}

/// Transcript the ASR stub returns and the Ollama reply (content + optional
/// tool call); swappable between turns.
#[derive(Clone, Default)]
struct Script(Arc<Mutex<(String, Option<Value>)>>);

impl Script {
    fn set(&self, transcript: &str, tool_call: Option<Value>) {
        *self.0.lock().unwrap() = (transcript.to_string(), tool_call);
    }
}

struct ScriptedAsr(Script);

#[tonic::async_trait]
impl Asr for ScriptedAsr {
    async fn transcribe(
        &self,
        _req: tonic::Request<TranscribeRequest>,
    ) -> Result<tonic::Response<TranscribeResponse>, tonic::Status> {
        let transcript = self.0 .0.lock().unwrap().0.clone();
        Ok(tonic::Response::new(TranscribeResponse {
            transcript,
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

/// Starts the ASR stub and the Ollama stub; returns (asr_url, ollama_url).
async fn spawn_asr_and_ollama(script: Script) -> (String, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let asr_url = format!("http://{}", listener.local_addr().unwrap());
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let asr = ScriptedAsr(script.clone());
    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(AsrServer::new(asr))
            .serve_with_incoming(incoming)
            .await
            .expect("serve asr");
    });
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move || {
                let script = script.clone();
                async move {
                    let (content, tool) = script.0.lock().unwrap().clone();
                    let mut message = json!({ "role": "assistant", "content": content });
                    if let Some(tool) = tool {
                        message["tool_calls"] = json!([{ "function": tool }]);
                    }
                    Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
                }
            }),
        );
    (asr_url, serve(router).await)
}

/// Resolver stub: `/play` and `/stop` answer after `STUB_DELAY_MS`.
async fn spawn_resolver() -> String {
    let router = Router::new()
        .route(
            "/play",
            post(|| async {
                delay().await;
                Json(contract("play/live-radio"))
            }),
        )
        .route(
            "/stop",
            post(|| async {
                delay().await;
                Json(contract("state/stopped"))
            }),
        )
        .route("/state", get(|| async { Json(contract("state/stopped")) }))
        .route("/catalog/match", get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, Json(Value::Null)) }));
    serve(router).await
}

/// Piper stub: `/speak` answers after `STUB_DELAY_MS`; counts calls.
async fn spawn_piper(calls: Arc<AtomicUsize>) -> String {
    let router = Router::new().route(
        "/speak",
        post(move || {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                delay().await;
                Json(json!({ "ok": true, "duration_ms": 10 }))
            }
        }),
    );
    serve(router).await
}

/// Satellite stub: `/play-canned/<id>` answers after `STUB_DELAY_MS` with 202
/// (`canned_ok`) or 404; records the ids asked for.
async fn spawn_satellite(canned_ok: bool, ids: Arc<Mutex<Vec<String>>>) -> String {
    let router = Router::new().route(
        "/play-canned/:id",
        post(move |axum::extract::Path(id): axum::extract::Path<String>| {
            let ids = ids.clone();
            async move {
                ids.lock().unwrap().push(id.clone());
                delay().await;
                if canned_ok {
                    (StatusCode::ACCEPTED, Json(json!({ "ok": true, "id": id })))
                } else {
                    (StatusCode::NOT_FOUND, Json(json!({ "error": "unknown_canned_id", "id": id })))
                }
            }
        }),
    );
    serve(router).await
}

struct OllamaEnv(Option<String>);

impl OllamaEnv {
    fn set(url: &str) -> Self {
        let prev = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", url);
        OllamaEnv(prev)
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

fn config(asr_url: String, resolver_url: String, tts_url: String, satellite_url: String) -> Config {
    Config {
        dry_run: false,
        resolver_url,
        tts_url,
        tts_enabled: true,
        tts_timeout_secs: 5,
        satellite_url,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer-lo-recv-confirm.json"),
        asr_url,
        asr_timeout_ms: 2000,
        ..Config::test_default()
    }
}

fn listen_request(turn_id: &str) -> axum::http::Request<axum::body::Body> {
    let boundary = "recv-confirm-boundary";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n--{boundary}--\r\n"
    );
    axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header(TURN_ID_HEADER, turn_id)
        .body(axum::body::Body::from(body))
        .expect("listen request")
}

/// Run one /listen turn; returns its spans and the handler's wall time.
fn listen_turn(rt: &tokio::runtime::Runtime, app: &Router, turn_id: &str) -> (Vec<Value>, u128) {
    test_capture_start();
    let app = app.clone();
    let req = listen_request(turn_id);
    let started = Instant::now();
    let _ = rt.block_on(async move { app.oneshot(req).await.expect("response") });
    let wall_ms = started.elapsed().as_millis();
    let spans = test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    (spans, wall_ms)
}

fn only<'a>(spans: &'a [Value], stage: &str) -> &'a Value {
    let found: Vec<&Value> = spans.iter().filter(|v| v["stage"] == stage).collect();
    let stages: Vec<&str> = spans.iter().filter_map(|v| v["stage"].as_str()).collect();
    assert_eq!(found.len(), 1, "exactly one {stage} span; got {stages:?}");
    found[0]
}

/// (start, end) of a span in ms since the epoch.
fn interval_ms(span: &Value) -> (f64, f64) {
    let start = span["t_start_unix_ns"].as_f64().expect("t_start_unix_ns") / 1_000_000.0;
    let dur = span["dur_ms"].as_f64().expect("dur_ms");
    (start, start + dur)
}

fn play_station_call(station: &str) -> Value {
    json!({ "name": "play_live_radio", "arguments": { "station": station, "heard_text": "play the radio" } })
}

// ── orch.recv ────────────────────────────────────────────────────────────────

/// Every /listen turn emits one `orch.recv` span whose `dur_ms` is the
/// handler's wall time (it covers the slow resolver call and is no longer than
/// the measured request), with `route_path`, `skill` and `via` set once the
/// routed skill has handled the turn: a regex-claimed "stop" and an
/// LLM-dispatched play that the aggregator picked.
// spec: latency-observability/outer-recv-span-wraps-every-listen-request
#[test]
fn recv_span_wraps_every_listen_turn_with_route_path_skill_and_via() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = Script::default();
    let (asr_url, ollama_url) = rt.block_on(spawn_asr_and_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);
    let resolver_url = rt.block_on(spawn_resolver());
    let piper_url = rt.block_on(spawn_piper(Arc::default()));
    let satellite_url = rt.block_on(spawn_satellite(true, Arc::default()));
    let app = router(
        ServerState::new(config(asr_url, resolver_url, piper_url, satellite_url)).expect("server state"),
    );

    for (transcript, tool, want_route, want_skill, want_via) in [
        ("stop", None, "claimed", "playback-control", "regex"),
        (
            "put something on for me",
            Some(play_station_call("bbc_radio_fourfm")),
            "aggregator_fallthrough",
            "bbc",
            "llm",
        ),
    ] {
        script.set(transcript, tool);
        let turn_id = Uuid::new_v4().to_string();
        let (spans, wall_ms) = listen_turn(&rt, &app, &turn_id);
        let recv = only(&spans, "orch.recv");
        assert_eq!(recv["turn_id"].as_str(), Some(turn_id.as_str()), "{transcript}: {recv}");
        let dur = recv["dur_ms"].as_f64().expect("dur_ms") as u128;
        assert!(
            dur >= STUB_DELAY_MS as u128 && dur <= wall_ms,
            "{transcript}: orch.recv dur_ms {dur} must be the handler wall time (resolver took {STUB_DELAY_MS} ms, request took {wall_ms} ms)"
        );
        assert_eq!(recv["attrs"]["route_path"], json!(want_route), "{transcript}: {recv}");
        assert_eq!(recv["attrs"]["skill"], json!(want_skill), "{transcript}: {recv}");
        assert_eq!(recv["attrs"]["via"], json!(want_via), "{transcript}: {recv}");
    }
}

// ── orch.tts.confirm ─────────────────────────────────────────────────────────

/// The optimistic live-station Play flow emits one `orch.tts.confirm` span in
/// the same turn as `orch.resolve`, overlapping it (confirmation runs
/// concurrently with `/play`), and its `dur_ms` covers the whole confirmation
/// dispatch: the satellite canned-WAV request when the phrase has one, the
/// canned request plus the Piper round-trip on canned fallback, and the Piper
/// round-trip alone when the phrase has no canned WAV.
// spec: latency-observability/optimistic-confirm-tts-span-emitted-on-play-flow
#[test]
fn optimistic_play_confirm_span_overlaps_resolve_and_times_the_dispatch() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = Script::default();
    let (asr_url, ollama_url) = rt.block_on(spawn_asr_and_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);

    // (label, station, satellite serves the canned WAV, want canned ids, want Piper calls, min dur)
    for (label, station, canned_ok, want_canned, want_piper, min_dur) in [
        ("canned", "bbc_radio_fourfm", true, vec!["playing_radio_4"], 0, STUB_DELAY_MS),
        ("canned fallback", "bbc_radio_fourfm", false, vec!["playing_radio_4"], 1, 2 * STUB_DELAY_MS),
        ("no canned WAV", "bbc_world_service", true, vec![], 1, STUB_DELAY_MS),
    ] {
        script.set("put something on for me", Some(play_station_call(station)));
        let resolver_url = rt.block_on(spawn_resolver());
        let piper_calls = Arc::new(AtomicUsize::new(0));
        let piper_url = rt.block_on(spawn_piper(piper_calls.clone()));
        let canned_ids = Arc::new(Mutex::new(Vec::new()));
        let satellite_url = rt.block_on(spawn_satellite(canned_ok, canned_ids.clone()));
        let app = router(
            ServerState::new(config(asr_url.clone(), resolver_url, piper_url, satellite_url))
                .expect("server state"),
        );

        let turn_id = Uuid::new_v4().to_string();
        let (spans, _) = listen_turn(&rt, &app, &turn_id);
        let confirm = only(&spans, "orch.tts.confirm");
        let resolve = only(&spans, "orch.resolve");
        assert_eq!(resolve["attrs"]["endpoint"], json!("/play"), "{label}: {resolve}");
        assert_eq!(confirm["turn_id"].as_str(), Some(turn_id.as_str()), "{label}: {confirm}");
        assert_eq!(resolve["turn_id"].as_str(), Some(turn_id.as_str()), "{label}: {resolve}");

        let (c_start, c_end) = interval_ms(confirm);
        let (r_start, r_end) = interval_ms(resolve);
        assert!(
            c_start < r_end && r_start < c_end,
            "{label}: confirm [{c_start}, {c_end}] must overlap resolve [{r_start}, {r_end}]"
        );

        assert_eq!(*canned_ids.lock().unwrap(), want_canned, "{label}: canned requests");
        assert_eq!(piper_calls.load(Ordering::SeqCst), want_piper, "{label}: Piper calls");
        let dur = confirm["dur_ms"].as_f64().expect("dur_ms");
        assert!(
            dur >= min_dur as f64,
            "{label}: orch.tts.confirm dur_ms {dur} must cover the whole dispatch (>= {min_dur} ms)"
        );
    }
}
