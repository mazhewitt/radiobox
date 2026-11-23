//! `latency-observability`: which spans a /listen turn emits (catalog probe,
//! error TTS), what their `attrs` may hold, the shape of `turn_id`, and the
//! `X-Radiobox-Turn` header on every outbound call (resolver and Piper).
//!
//! Its own test binary on purpose: span capture is a thread-local hook, and
//! span-capture tests flake when they share a binary with siblings. Every test
//! drives the router on a current_thread runtime so the spans land on the
//! capturing thread.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::Request;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_common::TURN_ID_HEADER;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use uuid::Uuid;

// ── helpers ──────────────────────────────────────────────────────────────────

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

fn base_config(resolver_url: String) -> Config {
    Config {
        dry_run: false,
        resolver_url,
        tts_url: "http://127.0.0.1:1".to_string(),
        tts_timeout_secs: 5,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer-lo-spans.json"),
        satellite_url: "http://127.0.0.1:1".to_string(),
        timers_enabled: true,
        // The ASR stub `spawn_ollama` started for this test.
        asr_url: ASR_URL.lock().unwrap().clone(),
        asr_timeout_ms: 2000,
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        ..Config::test_default()
    }
}

/// URL of the ASR stub started by the latest `spawn_ollama` (tests are
/// serialised by `env_lock`).
static ASR_URL: Mutex<String> = Mutex::new(String::new());

struct ScriptedAsr(OllamaScript);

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

const FAKE_WAV: &str = "RIFFfakeWAVE";

fn listen_request(boundary: &str, turn_id: Option<&str>) -> axum::http::Request<axum::body::Body> {
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\n{FAKE_WAV}\r\n--{boundary}--\r\n"
    );
    let mut b = axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        );
    if let Some(id) = turn_id {
        b = b.header(TURN_ID_HEADER, id);
    }
    b.body(axum::body::Body::from(body)).expect("listen request")
}

async fn serve(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), task)
}

/// Ollama stub: every `/api/chat` answers with the current `content` (also
/// the ASR stub's transcript) and, when set, one tool call. Both are swappable
/// between turns. The second field delays each `/api/chat` answer by that
/// many ms; the third counts `/api/chat` calls; the fourth keeps the
/// `model` each call asked for.
#[derive(Clone, Default)]
struct OllamaScript(
    Arc<Mutex<(String, Option<Value>)>>,
    Arc<AtomicU64>,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<String>>>,
);

impl OllamaScript {
    fn set(&self, content: &str, tool_call: Option<Value>) {
        *self.0.lock().unwrap() = (content.to_string(), tool_call);
    }
}

/// Starts the Ollama stub and, beside it, an ASR stub that transcribes every
/// clip as the script's current `content` (its URL goes to `ASR_URL`).
async fn spawn_ollama(script: OllamaScript) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    *ASR_URL.lock().unwrap() = format!("http://{}", listener.local_addr().unwrap());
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
            post(move |Json(body): Json<Value>| {
                let script = script.clone();
                async move {
                    script.2.fetch_add(1, Ordering::SeqCst);
                    let model = body["model"].as_str().unwrap_or("").to_string();
                    script.3.lock().unwrap().push(model);
                    let delay_ms = script.1.load(Ordering::SeqCst);
                    if delay_ms > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    let (content, tool) = script.0.lock().unwrap().clone();
                    let mut message = json!({ "role": "assistant", "content": content });
                    if let Some(tool) = tool {
                        message["tool_calls"] = json!([{ "function": tool }]);
                    }
                    Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
                }
            }),
        );
    serve(router).await
}

/// Per-route record of the `X-Radiobox-Turn` value each request carried
/// (`"<absent>"` when missing).
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<(String, String)>>>);

impl Seen {
    fn record(&self, route: &str, req: &Request) {
        let val = req
            .headers()
            .get(TURN_ID_HEADER)
            .map(|h| h.to_str().unwrap_or("").to_string())
            .unwrap_or_else(|| "<absent>".to_string());
        self.0.lock().unwrap().push((route.to_string(), val));
    }
    fn all(&self) -> Vec<(String, String)> {
        self.0.lock().unwrap().clone()
    }
    fn routes(&self) -> Vec<String> {
        self.all().into_iter().map(|(r, _)| r).collect()
    }
}

/// How the resolver stub answers `/catalog/match` and `/play`.
#[derive(Clone, Copy)]
enum Catalog {
    Hit(f64),
    Error,
}

async fn spawn_resolver(
    catalog: Catalog,
    play_ok: bool,
) -> (String, Seen, tokio::task::JoinHandle<()>) {
    let seen = Seen::default();
    let s = seen.clone();
    let router = Router::new().route(
        "/catalog/match",
        get(move |req: Request| {
            let s = s.clone();
            async move {
                s.record("/catalog/match", &req);
                match catalog {
                    Catalog::Hit(score) => (
                        StatusCode::OK,
                        Json(contract("catalog-match/programmes-index").with_field("score", json!(score))),
                    ),
                    // A bare 5xx: the probe collapses every failure to a miss,
                    // so the body is irrelevant.
                    Catalog::Error => (StatusCode::INTERNAL_SERVER_ERROR, Json(Value::Null)),
                }
            }
        }),
    );
    let s = seen.clone();
    let router = router.route(
        "/play",
        post(move |req: Request| {
            let s = s.clone();
            async move {
                s.record("/play", &req);
                if play_ok {
                    (StatusCode::OK, Json(contract("play/live-radio")))
                } else {
                    (StatusCode::BAD_GATEWAY, Json(contract("errors/upstream_bad")))
                }
            }
        }),
    );
    let s = seen.clone();
    let router = router.route(
        "/stop",
        post(move |req: Request| {
            let s = s.clone();
            async move {
                s.record("/stop", &req);
                (StatusCode::OK, Json(contract("state/stopped")))
            }
        }),
    );
    let s = seen.clone();
    let router = router.route(
        "/resolve/candidates",
        post(move |req: Request| {
            let s = s.clone();
            async move {
                s.record("/resolve/candidates", &req);
                Json(contract("resolve-candidates/basic"))
            }
        }),
    );
    let s = seen.clone();
    let router = router.route(
        "/play/chosen",
        post(move |req: Request| {
            let s = s.clone();
            async move {
                s.record("/play/chosen", &req);
                Json(contract("play-chosen/tier1-by-pid"))
            }
        }),
    );
    let s = seen.clone();
    let router = router
        .route(
            "/state",
            get(move |req: Request| {
                let s = s.clone();
                async move {
                    s.record("/state", &req);
                    Json(contract("state/playing-on-demand"))
                }
            }),
        )
        .route(
            "/unpause",
            post(|| async { (StatusCode::OK, Json(contract("unpause/playing"))) }),
        );
    let (url, task) = serve(router).await;
    (url, seen, task)
}

/// Piper stub recording each `/speak` call's `X-Radiobox-Turn`.
async fn spawn_piper() -> (String, Seen, tokio::task::JoinHandle<()>) {
    let seen = Seen::default();
    let s = seen.clone();
    let router = Router::new().route(
        "/speak",
        post(move |req: Request| {
            let s = s.clone();
            async move {
                s.record("/speak", &req);
                Json(json!({ "ok": true, "duration_ms": 10 }))
            }
        }),
    );
    let (url, task) = serve(router).await;
    (url, seen, task)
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

/// Run one /listen turn and return the span lines it emitted.
fn listen_turn(
    rt: &tokio::runtime::Runtime,
    app: &Router,
    boundary: &str,
    turn_id: Option<&str>,
) -> Vec<Value> {
    test_capture_start();
    let app = app.clone();
    let _ = rt.block_on(async move {
        app.oneshot(listen_request(boundary, turn_id))
            .await
            .expect("response")
    });
    test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

fn stages(spans: &[Value]) -> Vec<String> {
    spans
        .iter()
        .filter_map(|v| v["stage"].as_str().map(str::to_string))
        .collect()
}

fn probes(spans: &[Value]) -> Vec<&Value> {
    spans
        .iter()
        .filter(|v| v["stage"] == "orch.catalog_probe")
        .collect()
}

fn play_live_radio_call() -> Value {
    json!({ "name": "play_live_radio", "arguments": { "station": "bbc_radio_fourfm", "heard_text": "play radio 4" } })
}

// ── catalog probe ────────────────────────────────────────────────────────────

/// An unclaimed play-shaped utterance emits exactly one `orch.catalog_probe`
/// span per turn, with outcome `routed` / `below_threshold` / `miss_or_error`,
/// `attrs.score` whenever the probe matched (including below threshold), and
/// a `dur_ms` + `turn_id` that put it in the turn's waterfall.
// spec: latency-observability/a-probed-play-turn-emits-the-catalog-probe-span
#[test]
fn probed_play_turn_emits_catalog_probe_span_for_each_outcome() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    script.set("play the world at one", None);
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script));
    let _env = OllamaEnv::set(&ollama_url);

    for (catalog, want_outcome, want_score) in [
        (Catalog::Hit(1.0), "routed", Some(1.0)),
        (Catalog::Hit(0.5), "below_threshold", Some(0.5)),
        (Catalog::Error, "miss_or_error", None),
    ] {
        let (resolver_url, seen, resolver_task) = rt.block_on(spawn_resolver(catalog, true));
        let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));
        let turn_id = Uuid::new_v4().to_string();
        let spans = listen_turn(&rt, &app, "probe-boundary", Some(&turn_id));

        assert!(
            seen.routes().iter().any(|r| r == "/catalog/match"),
            "{want_outcome}: the probe must reach /catalog/match; got {:?}",
            seen.all()
        );
        let p = probes(&spans);
        assert_eq!(p.len(), 1, "{want_outcome}: one probe span; got {:?}", stages(&spans));
        let probe = p[0];
        assert_eq!(probe["attrs"]["outcome"], json!(want_outcome), "{probe}");
        match want_score {
            Some(score) => assert_eq!(probe["attrs"]["score"].as_f64(), Some(score), "{probe}"),
            None => assert!(probe["attrs"].get("score").is_none(), "{probe}"),
        }
        // Visible in the waterfall: a timed span of the same turn.
        assert_eq!(probe["turn_id"].as_str(), Some(turn_id.as_str()), "{probe}");
        assert_eq!(probe["component"], json!("orchestrator"), "{probe}");
        assert!(probe["dur_ms"].is_number(), "{probe}");
        assert!(probe["t_start_unix_ns"].is_number(), "{probe}");
        resolver_task.abort();
    }
    ollama_task.abort();
}

/// A claimed utterance ("stop") and an utterance that is not play-shaped
/// issue no probe and emit no `orch.catalog_probe` span.
// spec: latency-observability/a-turn-that-issues-no-probe-emits-no-probe-span
#[test]
fn turn_without_probe_emits_no_probe_span() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);

    for transcript in ["stop", "what time is it"] {
        script.set(transcript, None);
        let (resolver_url, seen, resolver_task) =
            rt.block_on(spawn_resolver(Catalog::Hit(1.0), true));
        let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));
        let spans = listen_turn(&rt, &app, "noprobe-boundary", Some(&Uuid::new_v4().to_string()));

        let st = stages(&spans);
        assert!(st.iter().any(|s| s == "orch.recv"), "{transcript}: turn ran; {st:?}");
        assert!(
            probes(&spans).is_empty(),
            "{transcript}: no orch.catalog_probe span expected; got {st:?}"
        );
        assert!(
            !seen.routes().iter().any(|r| r == "/catalog/match"),
            "{transcript}: no probe call expected; got {:?}",
            seen.all()
        );
        resolver_task.abort();
    }
    ollama_task.abort();
}

// ── error TTS ────────────────────────────────────────────────────────────────

/// A resolver failure on Play emits `orch.tts.error`; the same play turn
/// succeeding emits none (failure paths only).
// spec: latency-observability/error-tts-span-emitted-on-failure-paths-only
#[test]
fn error_tts_span_only_on_play_failure() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    script.set("play radio 4", Some(play_live_radio_call()));
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script));
    let _env = OllamaEnv::set(&ollama_url);

    for play_ok in [false, true] {
        let (resolver_url, seen, resolver_task) =
            rt.block_on(spawn_resolver(Catalog::Error, play_ok));
        let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));
        let spans = listen_turn(&rt, &app, "errtts-boundary", Some(&Uuid::new_v4().to_string()));
        let st = stages(&spans);
        assert!(
            seen.routes().iter().any(|r| r == "/play"),
            "play_ok={play_ok}: /play must be called; {:?}",
            seen.all()
        );
        let has_error_tts = st.iter().any(|s| s == "orch.tts.error");
        assert_eq!(
            has_error_tts, !play_ok,
            "play_ok={play_ok}: orch.tts.error presence wrong; stages {st:?}"
        );
        resolver_task.abort();
    }
    ollama_task.abort();
}

// ── turn_id shape ────────────────────────────────────────────────────────────

/// A self-minted `turn_id` is a UUID v4 whose 128 bits make a valid OTel
/// trace_id (32 lowercase hex, not all zero), and every emitted stage name is
/// usable verbatim as an OTel span name (non-empty, no whitespace).
// spec: latency-observability/turn-id-maps-cleanly-to-otel-trace-id
#[test]
fn turn_id_converts_to_otel_trace_id_and_stages_are_span_names() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    script.set("play radio 4", Some(play_live_radio_call()));
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script));
    let _env = OllamaEnv::set(&ollama_url);
    let (resolver_url, _seen, resolver_task) =
        rt.block_on(spawn_resolver(Catalog::Error, true));
    let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));

    let spans = listen_turn(&rt, &app, "otel-boundary", None);
    assert!(spans.len() >= 2, "need spans; got {:?}", stages(&spans));
    for span in &spans {
        let tid = span["turn_id"].as_str().expect("turn_id");
        let uuid: Uuid = tid.parse().expect("turn_id parses as a UUID");
        assert_eq!(uuid.get_version_num(), 4, "turn_id must be UUID v4: {tid}");
        let trace_id = uuid.as_u128();
        assert_ne!(trace_id, 0, "OTel trace_id must not be all zero");
        let hex = format!("{trace_id:032x}");
        assert_eq!(hex.len(), 32);
        assert_eq!(hex, tid.replace('-', "").to_lowercase());
        let stage = span["stage"].as_str().expect("stage");
        assert!(
            !stage.is_empty() && !stage.chars().any(char::is_whitespace),
            "stage must be a verbatim span name: {stage:?}"
        );
    }
    resolver_task.abort();
    ollama_task.abort();
}

// ── attrs ────────────────────────────────────────────────────────────────────

/// Every run of two or more consecutive words of `transcript`, lowercased.
fn transcript_word_runs(transcript: &str) -> Vec<String> {
    let words: Vec<String> = transcript
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut runs = Vec::new();
    for start in 0..words.len() {
        for end in start + 2..=words.len() {
            runs.push(words[start..end].join(" "));
        }
    }
    runs
}

/// Asserts every `attrs` value of every span is a string, number or boolean,
/// and that no string value carries the audio (raw or base64) or any run of
/// two or more words of the spoken transcript (so a leaked subject, query or
/// `heard_text` is caught, not just the whole utterance).
fn assert_attrs_bounded(label: &str, spans: &[Value], transcript: &str) -> usize {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(FAKE_WAV);
    let runs = transcript_word_runs(transcript);
    let mut n_attrs = 0;
    for span in spans {
        let attrs = span["attrs"].as_object().cloned().unwrap_or_default();
        for (k, v) in attrs {
            n_attrs += 1;
            assert!(
                v.is_string() || v.is_number() || v.is_boolean(),
                "{label}: attrs.{k} must be a scalar: {span}"
            );
            if let Some(s) = v.as_str() {
                assert!(
                    !s.contains(FAKE_WAV) && !s.contains(&b64),
                    "{label}: attrs.{k} carries audio: {span}"
                );
                let lower = s.to_lowercase();
                for run in &runs {
                    assert!(
                        !lower.contains(run.as_str()),
                        "{label}: attrs.{k} carries transcript words {run:?}: {span}"
                    );
                }
            }
        }
    }
    n_attrs
}

/// Every `attrs` value on every span is a string, number or boolean, and none
/// carries the audio bytes (raw or base64) or any part of the spoken
/// transcript. Three turns cover the free-text-prone paths: a probed play turn
/// (extracted subject beside the probe span), an LLM-scoped turn whose tool
/// call echoes `heard_text`, and a turn whose ASR call fails (`voice.asr`
/// error attrs).
// spec: latency-observability/attrs-contains-only-bounded-scalars
#[test]
fn span_attrs_are_bounded_scalars_without_audio_or_transcript() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);

    // 1. Probed play turn: the probe routes on the subject "the world at one".
    let transcript = "play the world at one";
    script.set(transcript, None);
    let (resolver_url, _seen, resolver_task) =
        rt.block_on(spawn_resolver(Catalog::Hit(1.0), true));
    let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));
    let spans = listen_turn(&rt, &app, "attrs-boundary", Some(&Uuid::new_v4().to_string()));
    let st = stages(&spans);
    assert!(st.iter().any(|s| s == "voice.asr"), "probe: {st:?}");
    assert!(st.iter().any(|s| s == "orch.catalog_probe"), "probe: {st:?}");
    let mut n_attrs = assert_attrs_bounded("probe", &spans, transcript);
    resolver_task.abort();

    // 2. LLM-scoped turn: the tool call carries the utterance as heard_text.
    let transcript = "put on bbc radio four for me";
    script.set(
        transcript,
        Some(json!({ "name": "play_live_radio", "arguments": { "station": "bbc_radio_fourfm", "heard_text": transcript } })),
    );
    let (resolver_url, seen, resolver_task) = rt.block_on(spawn_resolver(Catalog::Error, true));
    let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));
    let spans = listen_turn(&rt, &app, "attrs-llm-boundary", Some(&Uuid::new_v4().to_string()));
    assert!(
        seen.routes().iter().any(|r| r == "/play"),
        "llm: the tool call must reach /play; {:?}",
        seen.all()
    );
    let recv = spans
        .iter()
        .find(|v| v["stage"] == "orch.recv")
        .unwrap_or_else(|| panic!("llm: orch.recv span; {:?}", stages(&spans)));
    assert_eq!(recv["attrs"]["via"], json!("llm"), "llm: dispatched by the tool call; {recv}");
    n_attrs += assert_attrs_bounded("llm", &spans, transcript);
    resolver_task.abort();

    // 3. ASR failure: voice.asr carries error attrs, never audio. The audio
    //    fallback hands the clip to the Ollama stub, which "hears" the
    //    previous utterance again, so check that transcript too.
    let (resolver_url, _seen, resolver_task) = rt.block_on(spawn_resolver(Catalog::Error, true));
    let mut cfg = base_config(resolver_url);
    cfg.asr_url = "http://127.0.0.1:1".to_string();
    let app = router(ServerState::new(cfg).expect("server state"));
    let spans = listen_turn(&rt, &app, "attrs-asrfail-boundary", Some(&Uuid::new_v4().to_string()));
    let asr = spans
        .iter()
        .find(|v| v["stage"] == "voice.asr")
        .unwrap_or_else(|| panic!("asr-fail: voice.asr span; {:?}", stages(&spans)));
    assert_eq!(asr["ok"], json!(false), "asr-fail: {asr}");
    assert!(asr["attrs"]["error_kind"].is_string(), "asr-fail: {asr}");
    n_attrs += assert_attrs_bounded("asr-fail", &spans, transcript);
    resolver_task.abort();

    assert!(n_attrs > 0, "need some attrs to check");
    ollama_task.abort();
}

// ── header forwarding ────────────────────────────────────────────────────────

/// With an inbound `X-Radiobox-Turn`, every outbound call — resolver `/play`,
/// `/stop`, `/resolve/*`, and Piper `/speak` — carries the same id, and every
/// span the orchestrator emits for the turn uses it, including the
/// `orch.tts.error` span of a failing play.
// spec: latency-observability/orchestrator-test-asserts-header-inheritance-and-forwarding
// spec: latency-observability/orchestrator-inherits-turn-id-and-forwards-downstream
#[test]
fn inbound_turn_id_reaches_play_stop_resolve_and_piper() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);
    let (resolver_url, resolver_seen, resolver_task) =
        rt.block_on(spawn_resolver(Catalog::Error, true));
    let (piper_url, piper_seen, piper_task) = rt.block_on(spawn_piper());

    let mut cfg = base_config(resolver_url);
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url.clone();
    cfg.subsystems.on_demand_ranking = true;
    let app = router(ServerState::new(cfg).expect("server state"));

    let turns: [(&str, Option<Value>, &str); 3] = [
        ("play radio 4", Some(play_live_radio_call()), "/play"),
        (
            "play more or less",
            Some(json!({ "name": "play_audio", "arguments": { "name": "More or Less", "heard_text": "play more or less" } })),
            "/resolve/candidates",
        ),
        ("stop", None, "/stop"),
    ];
    for (i, (transcript, tool, want_route)) in turns.into_iter().enumerate() {
        script.set(transcript, tool);
        let before = resolver_seen.all().len();
        let turn_id = Uuid::new_v4().to_string();
        let spans = listen_turn(&rt, &app, &format!("fwd-boundary-{i}"), Some(&turn_id));

        let calls: Vec<(String, String)> = resolver_seen.all()[before..].to_vec();
        assert!(
            calls.iter().any(|(r, _)| r == want_route),
            "{transcript}: expected {want_route}; got {calls:?}"
        );
        for (route, val) in &calls {
            assert_eq!(val, &turn_id, "{transcript}: {route} header; all {calls:?}");
        }
        assert!(!spans.is_empty(), "{transcript}: spans expected");
        for span in &spans {
            assert_eq!(
                span["turn_id"].as_str(),
                Some(turn_id.as_str()),
                "{transcript}: span turn_id; {span}"
            );
        }
        if i == 0 {
            let speaks = piper_seen.all();
            assert!(!speaks.is_empty(), "play turn must call Piper /speak");
            for (_, val) in &speaks {
                assert_eq!(val, &turn_id, "Piper /speak header; {speaks:?}");
            }
        }
    }
    resolver_task.abort();

    // A failing play: the spoken error goes to Piper and its `orch.tts.error`
    // span belongs to the inherited turn too.
    let (resolver_url, failing_seen, resolver_task) =
        rt.block_on(spawn_resolver(Catalog::Error, false));
    let mut cfg = base_config(resolver_url);
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let app = router(ServerState::new(cfg).expect("server state"));
    script.set("play radio 4", Some(play_live_radio_call()));
    let speaks_before = piper_seen.all().len();
    let turn_id = Uuid::new_v4().to_string();
    let spans = listen_turn(&rt, &app, "fwd-boundary-fail", Some(&turn_id));

    let calls = failing_seen.all();
    assert!(calls.iter().any(|(r, _)| r == "/play"), "failing play: {calls:?}");
    for (route, val) in &calls {
        assert_eq!(val, &turn_id, "failing play: {route} header; all {calls:?}");
    }
    let error_tts: Vec<&Value> = spans.iter().filter(|v| v["stage"] == "orch.tts.error").collect();
    assert_eq!(error_tts.len(), 1, "failing play: one orch.tts.error; {:?}", stages(&spans));
    for span in &spans {
        assert_eq!(
            span["turn_id"].as_str(),
            Some(turn_id.as_str()),
            "failing play: span turn_id; {span}"
        );
    }
    let speaks = piper_seen.all()[speaks_before..].to_vec();
    assert!(!speaks.is_empty(), "failing play must speak the error via Piper");
    for (_, val) in &speaks {
        assert_eq!(val, &turn_id, "failing play: Piper /speak header; {speaks:?}");
    }
    resolver_task.abort();
    piper_task.abort();
    ollama_task.abort();
}

// ── voice.intent ─────────────────────────────────────────────────────────────

/// The `voice.intent` spans of a turn.
fn intent_spans(spans: &[Value]) -> Vec<&Value> {
    spans.iter().filter(|v| v["stage"] == "voice.intent").collect()
}

/// Ollama stub delay for the voice.intent timing tests: well above the rest
/// of an in-process turn, so a span that does not wrap the round trip
/// reports less.
const OLLAMA_DELAY_MS: u64 = 400;

/// An utterance no skill regex-claims goes to the aggregator, whose Ollama
/// call emits one `voice.intent` span with `scope=aggregator`, the model
/// name, and a `dur_ms` that covers the (delayed) Ollama round trip.
// spec: latency-observability/voice-intent-span-emitted-on-aggregator-llm-call
#[test]
fn aggregator_voice_intent_span_times_the_ollama_round_trip() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    script.set(
        "tell me what's currently playing",
        Some(json!({ "name": "now_playing", "arguments": { "heard_text": "tell me what's currently playing" } })),
    );
    script.1.store(OLLAMA_DELAY_MS, Ordering::SeqCst);
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);
    let (resolver_url, _seen, resolver_task) = rt.block_on(spawn_resolver(Catalog::Error, true));
    let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));

    let spans = listen_turn(&rt, &app, "intent-agg-boundary", Some(&Uuid::new_v4().to_string()));

    assert!(script.2.load(Ordering::SeqCst) >= 1, "the aggregator must call Ollama");
    let intents = intent_spans(&spans);
    assert_eq!(intents.len(), 1, "one voice.intent span; got {:?}", stages(&spans));
    let span = intents[0];
    assert_eq!(span["attrs"]["scope"], json!("aggregator"), "{span}");
    let model = span["attrs"]["model"].as_str().expect("attrs.model");
    let asked = script.3.lock().unwrap().clone();
    assert!(!model.is_empty() && asked.iter().all(|m| m == model), "{span} vs {asked:?}");
    let dur = span["dur_ms"].as_f64().expect("dur_ms");
    assert!(
        dur >= OLLAMA_DELAY_MS as f64,
        "dur_ms must cover the {OLLAMA_DELAY_MS} ms Ollama round trip; {span}"
    );
    resolver_task.abort();
    ollama_task.abort();
}

/// A skill that regex-claims the turn ("bbc") makes its own scoped Ollama
/// call: one `voice.intent` span with `scope=scoped`, `skill=bbc`, the model
/// name, and a `dur_ms` that covers the (delayed) Ollama round trip.
// spec: latency-observability/voice-intent-span-emitted-on-scoped-skill-llm-call
#[test]
fn scoped_voice_intent_span_times_the_ollama_round_trip() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    script.set(
        "play that bbc thing about climate",
        Some(json!({ "name": "play_audio", "arguments": { "query": "climate", "heard_text": "play that bbc thing about climate" } })),
    );
    script.1.store(OLLAMA_DELAY_MS, Ordering::SeqCst);
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);
    let (resolver_url, _seen, resolver_task) = rt.block_on(spawn_resolver(Catalog::Error, true));
    let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));

    let spans = listen_turn(&rt, &app, "intent-scoped-boundary", Some(&Uuid::new_v4().to_string()));

    assert!(script.2.load(Ordering::SeqCst) >= 1, "the BBC skill must call Ollama");
    let intents = intent_spans(&spans);
    assert_eq!(intents.len(), 1, "one voice.intent span; got {:?}", stages(&spans));
    let span = intents[0];
    assert_eq!(span["attrs"]["scope"], json!("scoped"), "{span}");
    assert_eq!(span["attrs"]["skill"], json!("bbc"), "{span}");
    let model = span["attrs"]["model"].as_str().expect("attrs.model");
    let asked = script.3.lock().unwrap().clone();
    assert!(!model.is_empty() && asked.iter().all(|m| m == model), "{span} vs {asked:?}");
    let dur = span["dur_ms"].as_f64().expect("dur_ms");
    assert!(
        dur >= OLLAMA_DELAY_MS as f64,
        "dur_ms must cover the {OLLAMA_DELAY_MS} ms Ollama round trip; {span}"
    );
    resolver_task.abort();
    ollama_task.abort();
}

/// A pure-regex turn ("stop") is dispatched straight to the resolver: Ollama
/// is never called and no `voice.intent` span is emitted.
// spec: latency-observability/voice-intent-span-is-suppressed-on-the-regex-fast-path
#[test]
fn regex_fast_path_turn_emits_no_voice_intent_span_and_skips_ollama() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    script.set("stop", None);
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script.clone()));
    let _env = OllamaEnv::set(&ollama_url);
    let (resolver_url, seen, resolver_task) = rt.block_on(spawn_resolver(Catalog::Error, true));
    let app = router(ServerState::new(base_config(resolver_url)).expect("server state"));

    let spans = listen_turn(&rt, &app, "intent-regex-boundary", Some(&Uuid::new_v4().to_string()));

    let st = stages(&spans);
    assert!(st.iter().any(|s| s == "orch.recv"), "turn ran; {st:?}");
    assert!(
        seen.routes().iter().any(|r| r == "/stop"),
        "the matched stop must reach the resolver; {:?}",
        seen.all()
    );
    assert_eq!(script.2.load(Ordering::SeqCst), 0, "a regex turn must not call Ollama");
    assert!(intent_spans(&spans).is_empty(), "no voice.intent span expected; {st:?}");
    resolver_task.abort();
    ollama_task.abort();
}

// ── stop failure ─────────────────────────────────────────────────────────────

/// Resolver stub whose `/stop` fails with `upstream_bad`.
async fn spawn_failing_stop_resolver() -> (String, Seen, tokio::task::JoinHandle<()>) {
    let seen = Seen::default();
    let s = seen.clone();
    let router = Router::new().route(
        "/stop",
        post(move |req: Request| {
            let s = s.clone();
            async move {
                s.record("/stop", &req);
                (StatusCode::BAD_GATEWAY, Json(contract("errors/upstream_bad")))
            }
        }),
    );
    let (url, task) = serve(router).await;
    (url, seen, task)
}

/// A failing Stop emits no `orch.tts.error` span even with TTS enabled,
/// while `orch.recv` ends not-ok with `attrs.outcome` naming the failure kind.
// spec: latency-observability/stop-failure-path-emits-no-error-tts-span
#[test]
fn stop_failure_emits_no_error_tts_span_and_recv_outcome_names_the_kind() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
    let rt = rt();
    let script = OllamaScript::default();
    script.set("stop", None);
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama(script));
    let _env = OllamaEnv::set(&ollama_url);
    let (resolver_url, seen, resolver_task) = rt.block_on(spawn_failing_stop_resolver());
    let (piper_url, _piper_seen, piper_task) = rt.block_on(spawn_piper());
    let mut cfg = base_config(resolver_url);
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let app = router(ServerState::new(cfg).expect("server state"));

    let spans = listen_turn(&rt, &app, "stopfail-boundary", Some(&Uuid::new_v4().to_string()));

    let st = stages(&spans);
    assert!(seen.routes().iter().any(|r| r == "/stop"), "{:?}", seen.all());
    assert!(!st.iter().any(|s| s == "orch.tts.error"), "no orch.tts.error; {st:?}");
    let recv = spans
        .iter()
        .find(|v| v["stage"] == "orch.recv")
        .unwrap_or_else(|| panic!("orch.recv span; {st:?}"));
    assert_eq!(recv["ok"], json!(false), "{recv}");
    assert_eq!(recv["attrs"]["outcome"], json!("resolve_failed"), "{recv}");
    resolver_task.abort();
    piper_task.abort();
    ollama_task.abort();
}
