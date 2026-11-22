/// Integration tests for turn_id propagation and span emission (tasks 2.8 & 2.9).
///
/// Uses an explicit current_thread runtime + radiobox_common's `test-support`
/// thread-local capture hook (`span::test_capture_start`/`test_capture_take`)
/// so span lines emitted during the request (now bare JSON on stderr, not
/// `tracing`) can be intercepted on the calling thread.
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::Request;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_common::TURN_ID_HEADER;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tower::util::ServiceExt;
use uuid::Uuid;

// ── helpers ──────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct CapturedHeaders(Arc<Mutex<Vec<String>>>);

impl CapturedHeaders {
    fn new() -> Self {
        CapturedHeaders(Arc::new(Mutex::new(Vec::new())))
    }
    fn push(&self, val: String) {
        self.0.lock().unwrap().push(val);
    }
    fn values(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn base_config() -> Config {
    Config {
        tts_url: "http://127.0.0.1:8091".to_string(),
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer.json"),
        satellite_url: "http://127.0.0.1:8081".to_string(),
        timers_enabled: true,
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        ..Config::test_default()
    }
}

/// Build a multipart /listen body with a fixed turn_id header.
fn listen_request_with_turn_id(
    boundary: &str,
    turn_id: &str,
) -> axum::http::Request<axum::body::Body> {
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n--{boundary}--\r\n"
    );
    axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(TURN_ID_HEADER, turn_id)
        .body(axum::body::Body::from(body))
        .expect("listen request")
}

fn listen_request_no_turn_id(boundary: &str) -> axum::http::Request<axum::body::Body> {
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n--{boundary}--\r\n"
    );
    axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body))
        .expect("listen request no turn_id")
}

// ── stub servers ─────────────────────────────────────────────────────────────

async fn spawn_ollama_play_live_radio(
    station: &'static str,
) -> (String, tokio::task::JoinHandle<()>) {
    let args = json!({ "station": station, "heard_text": "play radio 4" });
    let args = Arc::new(args);
    // Native `/api/chat` shape (post `tighten-voice-turn-latency-budget`).
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move || {
                let args = args.clone();
                async move {
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "play_live_radio",
                                    "arguments": *args
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), task)
}

async fn spawn_resolver_header_recorder() -> (String, CapturedHeaders, tokio::task::JoinHandle<()>)
{
    let captured = CapturedHeaders::new();
    let captured_clone = captured.clone();
    let router = Router::new()
        .route("/health", get(|| async { Json(json!({ "ok": true })) }))
        .route(
            "/play",
            post(move |req: Request| {
                let captured = captured_clone.clone();
                async move {
                    if let Some(hdr) = req.headers().get(TURN_ID_HEADER) {
                        captured.push(hdr.to_str().unwrap_or("").to_string());
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "state": "playing",
                            "title": "BBC Radio 4",
                            "tier": "tier2",
                            "source": "tier2",
                            "started_at": "2026-05-06T12:00:00Z"
                        })),
                    )
                }
            }),
        )
        .route(
            "/stop",
            post(|| async {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": { "kind": "internal", "message": "playback stop failed" }
                    })),
                )
            }),
        )
        .route(
            "/unpause",
            post(|| async { (StatusCode::OK, Json(json!({ "state": "playing" }))) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), captured, task)
}

// ── tests ─────────────────────────────────────────────────────────────────────

/// 2.8 — inbound X-Radiobox-Turn is forwarded to resolver; spans share the same turn_id.
#[test]
fn inbound_turn_id_forwarded_to_resolver_and_spans_share_it() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama_play_live_radio("bbc_radio_fourfm"));
    let (resolver_url, resolver_headers, resolver_task) =
        rt.block_on(spawn_resolver_header_recorder());

    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama_url);

    let mut cfg = base_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver_url;

    let app = router(ServerState::new(cfg).expect("server state"));

    let turn_id = Uuid::new_v4().to_string();
    test_capture_start();

    let _response = rt.block_on(async {
        app.oneshot(listen_request_with_turn_id("sp28-boundary", &turn_id))
            .await
            .expect("response")
    });

    // (a) resolver received the turn_id header
    let forwarded = resolver_headers.values();
    assert!(
        forwarded.iter().any(|v| v == &turn_id),
        "resolver must receive X-Radiobox-Turn={turn_id}, got: {forwarded:?}"
    );

    // (b)+(c) spans were emitted and all share the same turn_id
    let lines = test_capture_take();
    let spans: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();

    let stages: Vec<&str> = spans.iter().filter_map(|v| v["stage"].as_str()).collect();

    assert!(
        stages.contains(&"orch.recv"),
        "orch.recv span missing; got: {stages:?}"
    );
    assert!(
        stages.contains(&"voice.intent"),
        "voice.intent span missing; got: {stages:?}"
    );
    assert!(
        stages.contains(&"orch.resolve"),
        "orch.resolve span missing; got: {stages:?}"
    );
    assert!(
        stages.contains(&"orch.tts.confirm"),
        "orch.tts.confirm span missing (live-radio is optimistic play); got: {stages:?}"
    );

    for span in &spans {
        assert_eq!(
            span["turn_id"].as_str(),
            Some(turn_id.as_str()),
            "all spans must carry the inbound turn_id; span: {span}"
        );
    }

    // cleanup
    if let Some(prev) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    ollama_task.abort();
    resolver_task.abort();
}

/// 2.9 — Stop failure path emits no orch.tts.error span.
#[test]
fn stop_failure_emits_no_tts_error_span() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Ollama stub that returns playback_control stop (native `/api/chat` shape).
    let args = Arc::new(json!({ "action": "stop", "heard_text": "stop" }));
    let args_clone = args.clone();
    let ollama_router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move || {
                let args = args_clone.clone();
                async move {
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "playback_control",
                                    "arguments": *args
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    let (ollama_url, ollama_task) = rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, ollama_router).await.unwrap() });
        (format!("http://{addr}"), task)
    });

    // Resolver stub: /stop returns 500
    let resolver_router = Router::new()
        .route("/health", get(|| async { Json(json!({ "ok": true })) }))
        .route(
            "/stop",
            post(|| async {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": { "kind": "internal", "message": "stop failed" }
                    })),
                )
            }),
        )
        .route(
            "/unpause",
            post(|| async { (StatusCode::OK, Json(json!({ "state": "playing" }))) }),
        );
    let (resolver_url, resolver_task) = rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task =
            tokio::spawn(async move { axum::serve(listener, resolver_router).await.unwrap() });
        (format!("http://{addr}"), task)
    });

    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama_url);

    let mut cfg = base_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver_url;

    let app = router(ServerState::new(cfg).expect("server state"));

    let turn_id = Uuid::new_v4().to_string();
    test_capture_start();

    let _response = rt.block_on(async {
        app.oneshot(listen_request_with_turn_id("sp29-boundary", &turn_id))
            .await
            .expect("response")
    });

    let lines = test_capture_take();
    let spans: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();

    let stages: Vec<&str> = spans.iter().filter_map(|v| v["stage"].as_str()).collect();

    assert!(
        !stages.contains(&"orch.tts.error"),
        "Stop failure must not emit orch.tts.error; got stages: {stages:?}"
    );

    // orch.resolve should be present (the stop call was made)
    assert!(
        stages.contains(&"orch.resolve"),
        "orch.resolve must be emitted on stop; got: {stages:?}"
    );

    // cleanup
    if let Some(prev) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    ollama_task.abort();
    resolver_task.abort();
}

/// Missing X-Radiobox-Turn header: orchestrator generates one and tags turn_id_origin=self.
// spec: latency-observability/missing-header-is-tolerated-not-rejected
#[test]
fn missing_turn_id_header_is_generated_and_tagged() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let cfg = base_config();
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    let _response = rt.block_on(async {
        app.oneshot(listen_request_no_turn_id("sp-noturnid"))
            .await
            .expect("response")
    });

    let lines = test_capture_take();
    let spans: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();

    // At minimum orch.recv should have been emitted
    let recv_span = spans.iter().find(|v| v["stage"] == "orch.recv");
    assert!(
        recv_span.is_some(),
        "orch.recv must be emitted even without inbound turn_id"
    );

    // turn_id should be a valid UUID
    if let Some(span) = recv_span {
        let tid = span["turn_id"].as_str().expect("turn_id field");
        tid.parse::<Uuid>().expect("turn_id must be a valid UUID");
        assert_eq!(
            span["attrs"]["turn_id_origin"].as_str(),
            Some("self"),
            "self-generated turn_id must be tagged turn_id_origin=self"
        );
    }

    // Every span for the self-minted turn carries the tag, not just orch.recv.
    let self_tid = recv_span.expect("orch.recv")["turn_id"].clone();
    let turn_spans: Vec<&Value> = spans.iter().filter(|v| v["turn_id"] == self_tid).collect();
    let stages: Vec<&str> = turn_spans.iter().filter_map(|v| v["stage"].as_str()).collect();
    assert!(
        stages.iter().any(|s| *s != "orch.recv"),
        "need a non-orch.recv span to prove the tag spreads; got {stages:?}"
    );
    for span in &turn_spans {
        assert_eq!(
            span["attrs"]["turn_id_origin"].as_str(),
            Some("self"),
            "every span of a self-minted turn must carry turn_id_origin=self: {span}"
        );
    }

    if let Some(prev) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// An Ollama stub whose `/api/chat` always returns the given raw text content.
/// Serves both the GemmaText ASR fallback (when the real ASR is unreachable)
/// and the follow-up decider in one process.
async fn spawn_ollama_returning_content(
    content: &'static str,
) -> (String, tokio::task::JoinHandle<()>) {
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move || async move {
                Json(json!({
                    "message": { "role": "assistant", "content": content },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), task)
}

/// `/listen` multipart carrying `source=follow_up` + the echoed `epoch`.
fn follow_up_listen_request(boundary: &str, epoch: u64) -> axum::http::Request<axum::body::Body> {
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nfollow_up\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"epoch\"\r\n\r\n{epoch}\r\n\
         --{boundary}--\r\n"
    );
    axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body))
        .expect("listen request")
}

/// 7.2 — a resolved follow-up RUN turn keeps the `session_id` ANCHOR of the
/// originating wake turn while its `epoch` advances, so session-level trace
/// aggregation groups the wake turn and its clarification reply under ONE
/// `session_id` rather than splitting the round across two epochs. Also pins
/// the `pending_kind` / `rounds_used` join added in the same task.
#[test]
fn follow_up_run_turn_shares_session_id_across_advancing_epoch() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // `answer:radio4` both transcribes the reply (GemmaText fallback, the real
    // ASR is unreachable) AND classifies it as picking the closed candidate.
    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama_returning_content("answer:radio4"));
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama_url);

    let state = ServerState::new(base_config()).expect("server state");

    // Wake turn: epoch == session == 1, then open a closed follow-up window.
    rt.block_on(async {
        let epoch = state.conversation.begin_turn().await;
        assert_eq!(epoch, 1, "first wake turn mints epoch/session 1");
        state
            .conversation
            .open_follow_up(
                Clarification {
                    skill: "bbc".to_string(),
                    kind: ClarificationKind::WhichStation,
                    candidates: vec![Candidate {
                        id: "radio4".to_string(),
                        label: "Radio 4".to_string(),
                    }],
                    original_query: "the archers omnibus".to_string(),
                    prompt_spoken: "Which station?".to_string(),
                    rounds_used: 0,
                    on_dismiss: None,
                },
                Instant::now() + Duration::from_secs(30),
                1,
            )
            .await;
    });

    let app = router(state.clone());
    test_capture_start();
    let _response = rt.block_on(async {
        app.oneshot(follow_up_listen_request("sp72-boundary", 1))
            .await
            .expect("response")
    });

    let lines = test_capture_take();
    let spans: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let recv = spans
        .iter()
        .find(|v| v["stage"].as_str() == Some("orch.recv"))
        .unwrap_or_else(|| panic!("orch.recv span missing; spans: {spans:?}"));

    // session_id stays the wake turn's anchor (1) ...
    assert_eq!(
        recv["attrs"]["session_id"].as_i64(),
        Some(1),
        "session_id must stay the wake turn's anchor; span: {recv}"
    );
    // ... while `epoch` advanced to the follow-up RUN turn (2): ONE session,
    // two epochs — the clarification round is not split across session_ids.
    assert_eq!(
        recv["attrs"]["epoch"].as_i64(),
        Some(2),
        "epoch must advance on the follow-up RUN turn; span: {recv}"
    );
    assert_eq!(recv["attrs"]["source"].as_str(), Some("follow_up"));
    assert_eq!(
        recv["attrs"]["pending_kind"].as_str(),
        Some("which_station"),
        "the outstanding clarification kind must be joined to the span; span: {recv}"
    );
    assert_eq!(
        recv["attrs"]["rounds_used"].as_i64(),
        Some(0),
        "rounds_used must be joined to the span; span: {recv}"
    );

    if let Some(prev) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    ollama_task.abort();
}

// ── on-demand path: every resolver call carries the turn's id ───────────────

/// Ollama stub for the on-demand BBC path: every `/api/chat` answers with a
/// `play_audio` tool call for "More or Less" (the ranker, if consulted, gets an
/// unparseable reply and falls back to `merged[0]` — `/play/chosen` is still hit).
async fn spawn_ollama_play_audio() -> (String, tokio::task::JoinHandle<()>) {
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(|| async {
                Json(json!({
                    "message": {
                        "role": "assistant",
                        // Content doubles as the GemmaText ASR fallback's
                        // transcript (the real ASR is unreachable here).
                        "content": "play more or less",
                        "tool_calls": [{
                            "function": {
                                "name": "play_audio",
                                "arguments": { "name": "More or Less", "heard_text": "play more or less" }
                            }
                        }]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), task)
}

/// Per-route record of the `X-Radiobox-Turn` value each request carried
/// (`"<absent>"` when the header was missing, so a dropped header is visible).
#[derive(Clone, Default)]
struct RouteHeaders(Arc<Mutex<Vec<(String, String)>>>);

impl RouteHeaders {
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
}

async fn spawn_on_demand_resolver() -> (String, RouteHeaders, tokio::task::JoinHandle<()>) {
    use radiobox_orchestrator::resolve::contracts::contract;
    let seen = RouteHeaders::default();
    let route = |name: &'static str, case: &'static str, seen: RouteHeaders| {
        move |req: Request| {
            let seen = seen.clone();
            async move {
                seen.record(name, &req);
                Json(contract(case))
            }
        }
    };
    let router = Router::new()
        .route("/health", get(|| async { Json(json!({ "ok": true })) }))
        .route(
            "/resolve/candidates",
            post(route(
                "/resolve/candidates",
                "resolve-candidates/basic",
                seen.clone(),
            )),
        )
        .route(
            "/resolve/chosen",
            post(route(
                "/resolve/chosen",
                "resolve-chosen/tier1",
                seen.clone(),
            )),
        )
        .route(
            "/play/chosen",
            post(route(
                "/play/chosen",
                "play-chosen/tier1-by-pid",
                seen.clone(),
            )),
        )
        .route(
            "/state",
            get(route("/state", "state/playing-on-demand", seen.clone())),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), seen, task)
}

/// An on-demand voice play: `/resolve/candidates` and `/play/chosen` (and any
/// other resolver route the path reaches) carry the inbound turn's id.
#[test]
fn on_demand_resolver_calls_carry_the_inbound_turn_id() {
    let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let (ollama_url, ollama_task) = rt.block_on(spawn_ollama_play_audio());
    let (resolver_url, seen, resolver_task) = rt.block_on(spawn_on_demand_resolver());

    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama_url);

    let mut cfg = base_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver_url;
    // The ranked on-demand path (`/resolve/candidates` → `/play/chosen`), not
    // the legacy single `/play`.
    cfg.subsystems.on_demand_ranking = true;
    let app = router(ServerState::new(cfg).expect("server state"));

    let turn_id = Uuid::new_v4().to_string();
    let _response = rt.block_on(async {
        app.oneshot(listen_request_with_turn_id("od-boundary", &turn_id))
            .await
            .expect("response")
    });

    let calls = seen.all();
    let routes: Vec<&str> = calls.iter().map(|(r, _)| r.as_str()).collect();
    assert!(
        routes.contains(&"/resolve/candidates"),
        "on-demand path must reach /resolve/candidates; got: {calls:?}"
    );
    assert!(
        routes.contains(&"/play/chosen"),
        "on-demand path must reach /play/chosen; got: {calls:?}"
    );
    for (route, val) in &calls {
        assert_eq!(
            val, &turn_id,
            "{route} must carry X-Radiobox-Turn={turn_id}; all calls: {calls:?}"
        );
    }

    if let Some(prev) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    ollama_task.abort();
    resolver_task.abort();
}
