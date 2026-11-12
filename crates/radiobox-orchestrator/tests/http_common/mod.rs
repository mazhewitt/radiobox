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
use radiobox_orchestrator::config::Config;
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
    // Native `/api/chat` shape (post `tighten-voice-turn-latency-budget`).
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(|| async {
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "content": "Sorry, I didn\'t understand that."
                    },
                    "done": true,
                    "done_reason": "stop"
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

/// Resolver stub that tracks both `/volume/host` and `/unpause` POSTs in
/// order. `/volume/host` returns a valid `{ volume_percent, clamped }` body so
/// a volume command succeeds; `/unpause` returns `playing`. Used to assert that
/// a successful volume command during a ducked window still resumes playback.
pub async fn spawn_volume_unpause_tracking_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let vol_tracked = requests.clone();
    let unpause_tracked = requests.clone();

    let router = Router::new()
        .route(
            "/health",
            get(|| async { (StatusCode::OK, Json(json!({ "ok": true }))) }),
        )
        .route(
            "/volume/host",
            post(move || {
                let tracked = vol_tracked.clone();
                async move {
                    tracked
                        .lock()
                        .expect("volume tracker lock")
                        .push("volume/host".to_string());
                    (
                        StatusCode::OK,
                        Json(json!({ "volume_percent": 60, "clamped": false })),
                    )
                }
            }),
        )
        .route(
            "/unpause",
            post(move || {
                let tracked = unpause_tracked.clone();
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
    env_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn test_config() -> Config {
    Config {
        tts_url: "http://127.0.0.1:8091".to_string(),
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        satellite_url: "http://127.0.0.1:1".to_string(),
        timers_enabled: true,
        asr_url: "http://127.0.0.1:1".to_string(),
        asr_timeout_ms: 500,
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        ..Config::test_default()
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
    multipart_listen_request_bytes(
        boundary,
        wav.as_bytes(),
        source,
        capture_ms,
        wake_confidence,
        wake_model,
    )
}

/// 16 kHz mono s16 PCM WAV (44-byte header, silent samples) of exactly
/// `total_bytes` — the shape the satellite dispatches, so the orchestrator
/// can derive the audio duration from it.
pub fn pcm16k_wav(total_bytes: usize) -> Vec<u8> {
    let data_len = (total_bytes - 44) as u32;
    let mut w = Vec::with_capacity(total_bytes);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&16_000u32.to_le_bytes());
    w.extend_from_slice(&32_000u32.to_le_bytes()); // byte rate
    w.extend_from_slice(&2u16.to_le_bytes()); // block align
    w.extend_from_slice(&16u16.to_le_bytes()); // bits
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    w.resize(total_bytes, 0);
    w
}

pub fn multipart_listen_request_bytes(
    boundary: &str,
    wav: &[u8],
    source: Option<&str>,
    capture_ms: Option<&str>,
    wake_confidence: Option<&str>,
    wake_model: Option<&str>,
) -> Request<Body> {
    let mut body = Fields(Vec::new());
    body.push_str(&format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    ));
    body.0.extend_from_slice(wav);
    body.push_str("\r\n");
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
        .body(Body::from(body.0))
        .expect("listen request")
}

/// Byte buffer with a `push_str` so the text form fields read the same as
/// before the WAV part became binary-safe.
struct Fields(Vec<u8>);

impl Fields {
    fn push_str(&mut self, s: &str) {
        self.0.extend_from_slice(s.as_bytes());
    }
}

#[derive(Clone, Copy)]
pub enum BridgeMode {
    Success,
    SendFailedSuccessFalse,
    Unreachable5xx,
    /// The real bridge body when whatsmeow is not connected (500).
    NotConnected500,
}

pub async fn spawn_whatsapp_bridge_stub(mode: BridgeMode) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    spawn_whatsapp_bridge_stub_with_health(mode, None).await
}

/// Bridge stub whose `/api/health` answers 503 with `reason` (the Radiobox
/// patch's body) when `health_reason` is `Some`; 200 connected otherwise.
pub async fn spawn_whatsapp_bridge_stub_with_health(
    mode: BridgeMode,
    health_reason: Option<&'static str>,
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
                BridgeMode::NotConnected500 => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "success": false, "message": "Not connected to WhatsApp" })),
                )
                    .into_response(),
            }
        }
    };

    let router = Router::new()
        .route(
            "/api/health",
            get(move || async move {
                match health_reason {
                    None => Json(json!({ "status": "ok", "connected": true })).into_response(),
                    Some(reason) => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({
                            "connected": false,
                            "status": "disconnected",
                            "reason": reason,
                        })),
                    )
                        .into_response(),
                }
            }),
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
    // Native `/api/chat` shape (post `tighten-voice-turn-latency-budget`).
    let args = Arc::new(arguments);
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let args = args.clone();
                async move {
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": { "name": name, "arguments": *args }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    spawn_server(router).await
}

/// Build a horizon-aware open-meteo response body. Looks at the request's
/// query string for `forecast_days=N` and shapes the body to match the
/// real API: 1 day with hourly+current_weather for Today, 2 days with
/// 48 hourly entries for Tomorrow, 5 days daily-only for ThisWeek.
/// Defaults to a 1-day body if the parameter is missing.
fn open_meteo_body_for(qs: &str) -> serde_json::Value {
    let days = qs
        .split('&')
        .find_map(|kv| kv.strip_prefix("forecast_days="))
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1);
    match days {
        2 => {
            // Tomorrow shape: 2 daily entries, 48 hourly entries
            // (24 today + 24 tomorrow), current_weather populated.
            let mut hourly_time: Vec<String> =
                (0..24).map(|h| format!("2026-05-13T{:02}:00", h)).collect();
            hourly_time.extend((0..24).map(|h| format!("2026-05-14T{:02}:00", h)));
            json!({
                "daily": {
                    "time": ["2026-05-13", "2026-05-14"],
                    "temperature_2m_max": [18.4, 19.2],
                    "temperature_2m_min": [9.1, 10.3],
                    "precipitation_sum": [0.0, 1.2],
                    "weather_code": [1, 80]
                },
                "current_weather": {
                    "time": "2026-05-13T15:00",
                    "temperature": 16.4,
                    "weathercode": 2
                },
                "hourly": {
                    "time": hourly_time,
                    "temperature_2m": vec![12.0; 48],
                    "precipitation": vec![0.0; 48],
                    "weather_code": vec![1u32; 48],
                    "apparent_temperature": vec![11.5; 48]
                }
            })
        }
        5 => {
            // ThisWeek shape: 5 daily entries, no hourly, no
            // current_weather — `WeatherClient::fetch` bails if the
            // server returns either on a ThisWeek request.
            json!({
                "daily": {
                    "time": [
                        "2026-05-13", "2026-05-14", "2026-05-15",
                        "2026-05-16", "2026-05-17"
                    ],
                    "temperature_2m_max": [18.4, 19.2, 16.0, 14.4, 17.1],
                    "temperature_2m_min": [9.1, 10.3, 8.7, 7.2, 9.8],
                    "precipitation_sum": [0.0, 1.2, 4.5, 6.7, 0.3],
                    "weather_code": [1, 80, 61, 63, 2]
                }
            })
        }
        _ => {
            // Today shape (default): 1 daily entry, 24 hourly entries,
            // current_weather populated.
            let hourly_time: Vec<String> =
                (0..24).map(|h| format!("2026-05-13T{:02}:00", h)).collect();
            json!({
                "daily": {
                    "time": ["2026-05-13"],
                    "temperature_2m_max": [18.4],
                    "temperature_2m_min": [9.1],
                    "precipitation_sum": [0.0],
                    "weather_code": [1]
                },
                "current_weather": {
                    "time": "2026-05-13T15:00",
                    "temperature": 16.4,
                    "weathercode": 2
                },
                "hourly": {
                    "time": hourly_time,
                    "temperature_2m": vec![12.0; 24],
                    "precipitation": vec![0.0; 24],
                    "weather_code": vec![1u32; 24],
                    "apparent_temperature": vec![11.5; 24]
                }
            })
        }
    }
}

/// Stub open-meteo: returns a horizon-aware forecast body shaped to
/// match what the real API returns for `forecast_days=1`, `2`, or `5`.
/// Tuned to render cleanly through the `template_summary` fallback path
/// (mostly-sunny, 18°/9° highs/lows). Location label is decided by
/// `Preferences`, not the stub.
pub async fn spawn_open_meteo_stub() -> TestServer {
    let router = Router::new().route(
        "/v1/forecast",
        get(
            move |req: axum::http::Request<axum::body::Body>| async move {
                let qs = req.uri().query().unwrap_or("").to_string();
                Json(open_meteo_body_for(&qs))
            },
        ),
    );
    spawn_server(router).await
}

/// Like [`spawn_open_meteo_stub`] but records the inbound request's
/// query string on the returned `Arc<Mutex<Option<String>>>`. Lets
/// tests assert that the lat/lon (and other forecast params) reached
/// open-meteo as expected — useful for the preferences-plumbing
/// integration test.
pub async fn spawn_open_meteo_stub_capturing(
) -> (TestServer, std::sync::Arc<std::sync::Mutex<Option<String>>>) {
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
    let captured_clone = captured.clone();
    let router = Router::new().route(
        "/v1/forecast",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let captured = captured_clone.clone();
            async move {
                let qs = req.uri().query().unwrap_or("").to_string();
                let body = open_meteo_body_for(&qs);
                *captured.lock().expect("query string lock") = Some(qs);
                Json(body)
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

/// Smart Ollama stub for weather tests. Both `chat` (tool selection)
/// and `chat_text` (prose composition) now target the native `/api/chat`
/// endpoint (see `tighten-voice-turn-latency-budget` D2), so this stub
/// inspects the request body's `tools` field to decide which path:
/// - `tools` present → return a `weather_query` tool call (mirrors what
///   the production `ollama::chat` parser expects).
/// - `tools` absent → return `prose_reply` as `message.content` (the
///   shape `ollama::chat_text` parses).
///
/// Both interactions counted on the returned `Arc<Mutex<OllamaCalls>>`.
pub async fn spawn_weather_ollama_stub(
    horizon: &'static str,
    prose_reply: &'static str,
) -> (TestServer, Arc<Mutex<OllamaCalls>>) {
    let calls = Arc::new(Mutex::new(OllamaCalls::default()));
    let calls_clone = calls.clone();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let calls = calls_clone.clone();
                async move {
                    let mut c = calls.lock().expect("ollama calls lock");
                    if body.get("tools").is_some() {
                        c.tool_selection += 1;
                        let args = json!({
                            "horizon": horizon,
                            "heard_text": "what's the weather"
                        });
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "function": {
                                        "name": "weather_query",
                                        "arguments": args
                                    }
                                }]
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    } else {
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
    let calls_clone = calls.clone();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let calls = calls_clone.clone();
                async move {
                    let mut c = calls.lock().expect("ollama calls lock");
                    if body.get("tools").is_some() {
                        c.tool_selection += 1;
                        let args = json!({
                            "horizon": horizon,
                            "heard_text": "what's the weather"
                        });
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "function": {
                                        "name": "weather_query",
                                        "arguments": args
                                    }
                                }]
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                        .into_response()
                    } else {
                        c.prose += 1;
                        (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
                    }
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

/// Records the satellite calls a confirmation dispatch makes: which canned
/// ids were POSTed to `/play-canned/<id>`, and how many `/cancel-ack`s fired
/// (the Piper-fallback path issues one; the canned-success path must not).
#[derive(Default)]
pub struct SatelliteCannedCalls {
    pub play_canned: Vec<String>,
    pub cancel_ack: usize,
}

/// Satellite stub answering `/play-canned/<id>` (202, records the id) and
/// `/cancel-ack` (202, counts). Wire a config at it via
/// [`config_with_tts_satellite`] to assert audible timer-ack dispatch.
pub async fn spawn_canned_satellite() -> (TestServer, Arc<Mutex<SatelliteCannedCalls>>) {
    let calls = Arc::new(Mutex::new(SatelliteCannedCalls::default()));
    let play_tracked = calls.clone();
    let cancel_tracked = calls.clone();
    let router = Router::new()
        .route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let tracked = play_tracked.clone();
                    async move {
                        tracked
                            .lock()
                            .expect("canned calls lock")
                            .play_canned
                            .push(id.clone());
                        (
                            StatusCode::ACCEPTED,
                            Json(json!({ "id": id, "dispatched": true })),
                        )
                    }
                },
            ),
        )
        .route(
            "/cancel-ack",
            post(move || {
                let tracked = cancel_tracked.clone();
                async move {
                    tracked.lock().expect("canned calls lock").cancel_ack += 1;
                    StatusCode::ACCEPTED
                }
            }),
        );
    (spawn_server(router).await, calls)
}

/// Piper stub: `/speak` returns a success body with a stable `voice`, and
/// counts the calls so a test can assert the Piper-fallback path ran.
pub async fn spawn_piper_ok() -> (TestServer, Arc<Mutex<usize>>) {
    let count = Arc::new(Mutex::new(0usize));
    let tracked = count.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(_): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                *tracked.lock().expect("piper count lock") += 1;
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
    (spawn_server(router).await, count)
}

/// Piper stub that also captures the `text` field of every `/speak`
/// request, so a test can assert on the EXACT spoken confirmation string
/// (not merely that Piper was called) — used by the
/// `salvaged-state-change-announce-undo` HTTP test to prove the announce+
/// undo wording actually reached the TTS call, not just the JSON envelope.
pub async fn spawn_piper_capturing_text() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tracked = texts.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                let text = body
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                tracked.lock().expect("piper text capture lock").push(text);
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
    (spawn_server(router).await, texts)
}

/// Ollama stub whose `/api/chat` reply is free-form prose
/// (`message.content = content`, NO `tool_calls` array) regardless of
/// request shape — forces `parse_tool_call` down the
/// `salvage_prose_tool_call` fallback (`ToolCall.salvaged = true`) on
/// every call, matching the F4/F5 mechanism. Used to exercise a single
/// call site (e.g. the aggregator fallthrough, which makes exactly one
/// `/api/chat` call per turn when no picker is configured) without the
/// picker-vs-intent discrimination `spawn_ollama_picker_and_prose_stub`
/// needs.
pub async fn spawn_ollama_returning_prose(content: String) -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let content = content.clone();
                async move {
                    Json(json!({
                        "message": { "role": "assistant", "content": content },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    spawn_server(router).await
}

/// Ollama stub that distinguishes the skill-picker's `pick_skill` call
/// from a scoped/aggregator intent `chat` call by request shape:
/// `pick_skill` sends no `tools` field at all, while `chat` always does
/// (see `ollama.rs`). The picker call is answered with `picked_skill` as
/// bare content (the one-token picker contract); the intent call is
/// answered with `prose_tool_call` as free-form `message.content` and NO
/// `tool_calls` array — forcing `parse_tool_call` down the
/// `salvage_prose_tool_call` fallback, exactly the F4/F5 mechanism. Used
/// to exercise the REAL `ollama.rs` → `TimerSkill::dispatch` →
/// `dispatch_timer` plumbing end-to-end via `/say`, rather than a
/// hand-passed `salvaged` literal.
pub async fn spawn_ollama_picker_and_prose_stub(
    picked_skill: &'static str,
    prose_tool_call: String,
) -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let prose_tool_call = prose_tool_call.clone();
                async move {
                    if body.get("tools").is_some() {
                        // Scoped intent call (TimerSkill::dispatch):
                        // reply with prose content, no tool_calls array.
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "content": prose_tool_call
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    } else {
                        // Skill-picker call: bare one-token id.
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "content": picked_skill
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    }
                }
            }),
        );
    spawn_server(router).await
}

/// `test_config` with TTS enabled and the TTS + satellite URLs pointed at
/// stubs, so a confirmation dispatch actually POSTs `/play-canned/<id>` (or
/// falls back to Piper `/speak`) instead of being a no-op.
///
/// `dry_run` is cleared: the satellite client (like every resolve call) is
/// gated on `cfg.dry_run`, so leaving it set would short-circuit
/// `play_canned` to a no-op before any HTTP request reaches the stub. Timer
/// commands make no resolver call (`stop_everything`'s `resolve::stop`
/// failure is caught + logged), so a stubless resolver is harmless here.
pub fn config_with_tts_satellite(tts_url: &str, satellite_url: &str) -> Config {
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.tts_enabled = true;
    cfg.tts_url = tts_url.to_string();
    cfg.satellite_url = satellite_url.to_string();
    cfg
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
