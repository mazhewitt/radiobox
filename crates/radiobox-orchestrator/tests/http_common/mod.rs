//! Shared helpers for the `http_*` integration tests covering /say and
//! /listen behaviour. Moved out of `src/http.rs` to keep that module
//! focused on production code; the unit-level helpers (Envelope shape,
//! AsrOutcome mapping) stay alongside their types.
#![allow(dead_code)]

use std::sync::{Arc, Mutex, OnceLock};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::config::{AsrFallback, Config};
use serde_json::{json, Value};
use tower::util::ServiceExt;

pub struct TestServer {
    pub base_url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn spawn_server(router: Router) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr = listener.local_addr().expect("listener addr");
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve router");
    });

    TestServer {
        base_url: format!("http://{}", addr),
        task,
    }
}

pub async fn spawn_prose_ollama_stub() -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/v1/chat/completions",
            post(|| async {
                Json(json!({
                    "choices": [
                        {
                            "message": {
                                "role": "assistant",
                                "content": "Sorry, I didn\'t understand that."
                            }
                        }
                    ]
                }))
            }),
        );

    spawn_server(router).await
}

pub async fn spawn_unpause_tracking_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let tracked = requests.clone();

    let router = Router::new()
        .route(
            "/health",
            get(|| async { (StatusCode::OK, Json(json!({ "ok": true }))) }),
        )
        .route(
            "/unpause",
            post(move || {
                let tracked = tracked.clone();
                async move {
                    tracked
                        .lock()
                        .expect("unpause tracker lock")
                        .push("unpause".to_string());
                    (StatusCode::OK, Json(json!({ "state": "playing" })))
                }
            }),
        );

    (spawn_server(router).await, requests)
}

pub fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Acquire the env_lock, recovering transparently from a prior test's
/// panic. Without this every test downstream of a single panicked one
/// would PoisonError-cascade — an unhelpful failure mode given the lock
/// guards a process-global env var, not state the current test owns.
pub fn env_guard() -> std::sync::MutexGuard<'static, ()> {
    env_lock().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn test_config() -> Config {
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
        timer_state_path: std::env::temp_dir()
            .join(format!("radiobox-test-timer-{}.json", uuid::Uuid::new_v4())),
        satellite_url: "http://127.0.0.1:1".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: true,
        asr_url: "http://127.0.0.1:1".to_string(),
        asr_timeout_ms: 500,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-test-activations-{}", uuid::Uuid::new_v4())),
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir()
            .join(format!("radiobox-test-preferences-{}.json", uuid::Uuid::new_v4())),
        skill_picker_enabled: false,
        skill_picker_kind: radiobox_orchestrator::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from("/tmp/radiobox-test-picker-weights.json"),
        skill_picker_confidence_threshold: 0.7,
        spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
    }
}

pub fn multipart_listen_request(
    boundary: &str,
    wav: &str,
    source: Option<&str>,
    capture_ms: Option<&str>,
    wake_confidence: Option<&str>,
    wake_model: Option<&str>,
) -> Request<Body> {
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\n{wav}\r\n"
    );
    if let Some(source) = source {
        body.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\n{source}\r\n"
        ));
    }
    if let Some(capture_ms) = capture_ms {
        body.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"capture_ms\"\r\n\r\n{capture_ms}\r\n"
        ));
    }
    if let Some(wake_confidence) = wake_confidence {
        body.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"wake_confidence\"\r\n\r\n{wake_confidence}\r\n"
        ));
    }
    if let Some(wake_model) = wake_model {
        body.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"wake_model\"\r\n\r\n{wake_model}\r\n"
        ));
    }
    body.push_str(&format!("--{boundary}--\r\n"));

    Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .expect("listen request")
}

#[derive(Clone, Copy)]
pub enum BridgeMode {
    Success,
    SendFailedSuccessFalse,
    Unreachable5xx,
}

pub async fn spawn_whatsapp_bridge_stub(
    mode: BridgeMode,
) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_clone = calls.clone();

    let send_handler = move |Json(body): Json<Value>| {
        let calls = calls_clone.clone();
        async move {
            calls.lock().expect("calls lock").push(body);
            match mode {
                BridgeMode::Success => (
                    StatusCode::OK,
                    Json(json!({ "success": true, "message": "ok" })),
                )
                    .into_response(),
                BridgeMode::SendFailedSuccessFalse => (
                    StatusCode::OK,
                    Json(json!({ "success": false, "message": "group not found" })),
                )
                    .into_response(),
                BridgeMode::Unreachable5xx => {
                    (StatusCode::INTERNAL_SERVER_ERROR, "down").into_response()
                }
            }
        }
    };

    let router = Router::new()
        .route(
            "/api/health",
            get(|| async { Json(json!({ "status": "ok", "connected": true })) }),
        )
        .route("/api/send", post(send_handler));

    (spawn_server(router).await, calls)
}

pub fn config_with_bridge(bridge_url: &str, jid: &str) -> Config {
    let mut cfg = test_config();
    cfg.whatsapp_bridge_url = bridge_url.to_string();
    cfg.shopping_list_group_jid = jid.to_string();
    cfg
}

pub async fn spawn_ollama_returning_tool(name: &'static str, arguments: Value) -> TestServer {
    let arg_str = arguments.to_string();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/v1/chat/completions",
            post(move || async move {
                Json(json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "id": "call_1",
                                "type": "function",
                                "function": { "name": name, "arguments": arg_str }
                            }]
                        }
                    }]
                }))
            }),
        );
    spawn_server(router).await
}

/// Stub open-meteo: returns a fixed one-day forecast for any
/// `/v1/forecast` request. The body matches the shape `WeatherClient`
/// parses (daily arrays of temperatures, precipitation, weather codes)
/// and is tuned to render cleanly through the `template_summary`
/// fallback path (mostly-sunny, 18°/9° highs/lows). Location label
/// is decided by `Preferences`, not the stub.
pub async fn spawn_open_meteo_stub() -> TestServer {
    let router = Router::new().route(
        "/v1/forecast",
        get(|| async {
            Json(json!({
                "daily": {
                    "time": ["2026-05-13"],
                    "temperature_2m_max": [18.4],
                    "temperature_2m_min": [9.1],
                    "precipitation_sum": [0.0],
                    "weather_code": [1]
                }
            }))
        }),
    );
    spawn_server(router).await
}

/// Like [`spawn_open_meteo_stub`] but records the inbound request's
/// query string on the returned `Arc<Mutex<Option<String>>>`. Lets
/// tests assert that the lat/lon (and other forecast params) reached
/// open-meteo as expected — useful for the preferences-plumbing
/// integration test.
pub async fn spawn_open_meteo_stub_capturing()
-> (TestServer, std::sync::Arc<std::sync::Mutex<Option<String>>>) {
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
    let captured_clone = captured.clone();
    let router = Router::new().route(
        "/v1/forecast",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let captured = captured_clone.clone();
            async move {
                let qs = req.uri().query().unwrap_or("").to_string();
                *captured.lock().expect("query string lock") = Some(qs);
                Json(json!({
                    "daily": {
                        "time": ["2026-05-13"],
                        "temperature_2m_max": [18.4],
                        "temperature_2m_min": [9.1],
                        "precipitation_sum": [0.0],
                        "weather_code": [1]
                    }
                }))
            }
        }),
    );
    (spawn_server(router).await, captured)
}

/// Stub open-meteo whose `/v1/forecast` returns HTTP 500. Use this for
/// the fetch-failure test — `WeatherClient::fetch` should error.
pub async fn spawn_open_meteo_500() -> TestServer {
    let router = Router::new().route(
        "/v1/forecast",
        get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
    );
    spawn_server(router).await
}

/// Smart Ollama stub for weather tests. The two paths hit different
/// endpoints since `chat_text` (prose) targets the native `/api/chat`
/// (to pass `think: false`) and `chat` (tool selection) still targets
/// the OpenAI-compat `/v1/chat/completions`.
/// - **Tool-selection** (`/v1/chat/completions`): returns a
///   `weather_query` tool call with the supplied horizon.
/// - **Prose composition** (`/api/chat`): returns `prose_reply` as the
///   assistant message content, in the native response shape.
///
/// Both interactions counted on the returned `Arc<Mutex<OllamaCalls>>`.
pub async fn spawn_weather_ollama_stub(
    horizon: &'static str,
    prose_reply: &'static str,
) -> (TestServer, Arc<Mutex<OllamaCalls>>) {
    let calls = Arc::new(Mutex::new(OllamaCalls::default()));
    let calls_tool = calls.clone();
    let calls_prose = calls.clone();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/v1/chat/completions",
            post(move |Json(_body): Json<Value>| {
                let calls = calls_tool.clone();
                async move {
                    let mut c = calls.lock().expect("ollama calls lock");
                    c.tool_selection += 1;
                    let args = json!({
                        "horizon": horizon,
                        "heard_text": "what's the weather"
                    });
                    Json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "id": "call_1",
                                    "type": "function",
                                    "function": {
                                        "name": "weather_query",
                                        "arguments": args.to_string()
                                    }
                                }]
                            }
                        }]
                    }))
                }
            }),
        )
        .route(
            "/api/chat",
            post(move |Json(_body): Json<Value>| {
                let calls = calls_prose.clone();
                async move {
                    let mut c = calls.lock().expect("ollama calls lock");
                    c.prose += 1;
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "content": prose_reply
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(router).await, calls)
}

/// Variant of [`spawn_weather_ollama_stub`] whose prose-composition
/// branch returns HTTP 500. The tool-selection branch still emits a
/// valid `weather_query` tool call so the orchestrator reaches the
/// prose call and exercises the template-fallback path.
pub async fn spawn_weather_ollama_stub_prose_500(
    horizon: &'static str,
) -> (TestServer, Arc<Mutex<OllamaCalls>>) {
    let calls = Arc::new(Mutex::new(OllamaCalls::default()));
    let calls_tool = calls.clone();
    let calls_prose = calls.clone();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/v1/chat/completions",
            post(move |Json(_body): Json<Value>| {
                let calls = calls_tool.clone();
                async move {
                    let mut c = calls.lock().expect("ollama calls lock");
                    c.tool_selection += 1;
                    let args = json!({
                        "horizon": horizon,
                        "heard_text": "what's the weather"
                    });
                    Json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "id": "call_1",
                                    "type": "function",
                                    "function": {
                                        "name": "weather_query",
                                        "arguments": args.to_string()
                                    }
                                }]
                            }
                        }]
                    }))
                    .into_response()
                }
            }),
        )
        .route(
            "/api/chat",
            post(move || {
                let calls = calls_prose.clone();
                async move {
                    let mut c = calls.lock().expect("ollama calls lock");
                    c.prose += 1;
                    (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
                }
            }),
        );
    (spawn_server(router).await, calls)
}

#[derive(Debug, Default)]
pub struct OllamaCalls {
    pub tool_selection: usize,
    pub prose: usize,
}

/// Satellite stub whose `/chime/start` never returns — keeps
/// `chime.is_active()` true across the duration of a test request.
pub async fn spawn_hanging_satellite_stub() -> TestServer {
    let router = Router::new()
        .route(
            "/chime/start",
            post(|| async {
                std::future::pending::<()>().await;
                Json(json!({}))
            }),
        )
        .route(
            "/chime/stop",
            post(|| async { Json(json!({ "stopped": true })) }),
        );
    spawn_server(router).await
}

pub async fn post_say_text(app: Router, text: &str) -> (StatusCode, Value) {
    let body_str = serde_json::to_string(&json!({ "text": text })).unwrap();
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/say")
                .header("content-type", "application/json")
                .body(Body::from(body_str))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&bytes).expect("json");
    (status, json)
}
