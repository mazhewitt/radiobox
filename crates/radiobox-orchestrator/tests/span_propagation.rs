/// Integration tests for turn_id propagation and span emission (tasks 2.8 & 2.9).
///
/// Uses an explicit current_thread runtime + `tracing::subscriber::with_default` so
/// span events emitted during the request can be captured in a thread-local buffer.
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_common::TURN_ID_HEADER;
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tower::util::ServiceExt;
use tracing::subscriber::with_default;
use tracing_subscriber::layer::SubscriberExt;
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

struct SpanCapture(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for SpanCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().target() == "radiobox.span" {
            let mut visitor = MsgVisitor(String::new());
            event.record(&mut visitor);
            self.0.lock().unwrap().push(visitor.0);
        }
    }
}

struct MsgVisitor(String);
impl tracing::field::Visit for MsgVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_string();
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

fn make_capture() -> (
    impl tracing::Subscriber + Send + Sync,
    Arc<Mutex<Vec<String>>>,
) {
    let buf = Arc::new(Mutex::new(Vec::<String>::new()));
    let layer = SpanCapture(buf.clone());
    let sub = tracing_subscriber::registry().with(layer);
    (sub, buf)
}

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn base_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: true,
        tts_url: "http://127.0.0.1:8091".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer.json"),
        satellite_url: "http://127.0.0.1:8081".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: true,
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir().join(format!(
            "radiobox-test-activations-{}",
            uuid::Uuid::new_v4()
        )),
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-test-preferences-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: radiobox_orchestrator::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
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
    let (sub, span_buf) = make_capture();

    let _response = with_default(sub, || {
        rt.block_on(async {
            app.oneshot(listen_request_with_turn_id("sp28-boundary", &turn_id))
                .await
                .expect("response")
        })
    });

    // (a) resolver received the turn_id header
    let forwarded = resolver_headers.values();
    assert!(
        forwarded.iter().any(|v| v == &turn_id),
        "resolver must receive X-Radiobox-Turn={turn_id}, got: {forwarded:?}"
    );

    // (b)+(c) spans were emitted and all share the same turn_id
    let lines = span_buf.lock().unwrap();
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
    let (sub, span_buf) = make_capture();

    let _response = with_default(sub, || {
        rt.block_on(async {
            app.oneshot(listen_request_with_turn_id("sp29-boundary", &turn_id))
                .await
                .expect("response")
        })
    });

    let lines = span_buf.lock().unwrap();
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

    let (sub, span_buf) = make_capture();
    let _response = with_default(sub, || {
        rt.block_on(async {
            app.oneshot(listen_request_no_turn_id("sp-noturnid"))
                .await
                .expect("response")
        })
    });

    let lines = span_buf.lock().unwrap();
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
fn follow_up_listen_request(
    boundary: &str,
    epoch: u64,
) -> axum::http::Request<axum::body::Body> {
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
                },
                Instant::now() + Duration::from_secs(30),
                1,
            )
            .await;
    });

    let app = router(state.clone());
    let (sub, span_buf) = make_capture();
    let _response = with_default(sub, || {
        rt.block_on(async {
            app.oneshot(follow_up_listen_request("sp72-boundary", 1))
                .await
                .expect("response")
        })
    });

    let lines = span_buf.lock().unwrap();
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
