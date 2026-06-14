//! Shared stubs and helpers for the split-by-group mcp_contract_* integration tests.
//!
//! Lives in a subdirectory so Cargo treats it as a regular module rather than
//! a test binary. Each `tests/mcp_contract_<group>.rs` file does
//! `mod mcp_contract_common;` to pull in these helpers.

use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::Path;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::http;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

#[derive(Clone)]
pub struct TestServer {
    pub base_url: String,
    task: std::sync::Arc<tokio::task::JoinHandle<()>>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub fn lock_env() -> std::sync::MutexGuard<'static, ()> {
    env_lock().lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub struct EnvGuard {
    prev: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    pub fn set(&mut self, key: &str, value: &str) {
        self.prev.push((key.to_string(), std::env::var(key).ok()));
        std::env::set_var(key, value);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.prev.drain(..).rev() {
            if let Some(v) = value {
                std::env::set_var(&key, v);
            } else {
                std::env::remove_var(&key);
            }
        }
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
        task: std::sync::Arc::new(task),
    }
}

pub async fn spawn_resolver_stub(healthy: bool) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind resolver listener");
    let addr = listener.local_addr().expect("resolver listener addr");
    let base_url = format!("http://{}", addr);

    let router = Router::new()
        .route(
            "/stream.m3u8",
            get(|| async { (StatusCode::OK, "#EXTM3U\n") }),
        )
        .route(
            "/health",
            get(move || async move {
                if healthy {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "vpn": { "connected": true, "detected_country": "GB", "last_check": "2026-04-27T12:00:00Z" },
                            "browser": { "running": true }
                        })),
                    )
                } else {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({"error": "resolver unhealthy"})),
                    )
                }
            }),
        )
        .route(
            "/search",
            post(|| async {
                Json(json!({
                    "snapshot": "1. In Our Time\n2. More or Less"
                }))
            }),
        )
        .route(
            "/resolve",
            post(|Json(body): Json<Value>| async move {
                let name = body.get("name").and_then(Value::as_str).unwrap_or("");
                if name == "Station Xyzzy" {
                    (
                        StatusCode::NOT_FOUND,
                        Json(json!({
                            "error": {
                                "kind": "unknown_entity",
                                "message": "Unknown station 'Station Xyzzy'"
                            }
                        }))
                    )
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "tier": "tier3",
                            "title": "Example Programme",
                            "stream_url": "https://www.bbc.co.uk/sounds/play/p0123456"
                        }))
                    )
                }
            }),
        )
        .route(
            "/state",
            get(|| async {
                Json(json!({
                    "state": "playing",
                    "mediaTime": 10.0,
                    "duration": 3600.0,
                    "source": "https://example.invalid/audio.m3u8"
                }))
            }),
        )
        .route(
            "/seek",
            post(|axum::Json(body): axum::Json<Value>| async move {
                let mode = body.get("mode").and_then(Value::as_str).unwrap_or("absolute");
                match mode {
                    // add-time-based-seek: on-demand mid-episode forward.
                    "relative_on_demand" => Json(json!({
                        "ok": true,
                        "position_s": 600,
                        "clamped": null,
                    })),
                    "relative_within_buffer" => Json(json!({
                        "ok": true,
                        "status": "seeked",
                        "position_s": 600,
                    })),
                    _ => Json(json!({ "ok": true, "position_s": 0 })),
                }
            }),
        )
        .route(
            "/volume/host",
            post(|| async {
                Json(json!({ "volume_percent": 60, "clamped": false }))
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve resolver stub");
    });

    TestServer {
        base_url,
        task: std::sync::Arc::new(task),
    }
}

pub async fn spawn_ollama_stub(healthy: bool) -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(move || async move {
                if healthy {
                    (StatusCode::OK, Json(json!({ "models": [] })))
                } else {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({ "error": "ollama unavailable" })),
                    )
                }
            }),
        )
        .route(
            "/api/chat",
            post(|| async {
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "tool_calls": [{
                            "function": {
                                "name": "play_live_radio",
                                "arguments": {"station": "Radio 4", "heard_text": "play radio 4"}
                            }
                        }]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );

    spawn_server(router).await
}

pub async fn spawn_ollama_tool_stub(name: &'static str, arguments: Value) -> TestServer {
    let arguments = Arc::new(arguments);
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let arguments = arguments.clone();
                async move {
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": name,
                                    "arguments": *arguments
                                }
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

pub async fn spawn_ollama_prose_stub(reply: &'static str) -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || async move {
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "content": reply
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );

    spawn_server(router).await
}

pub type EventLog = Arc<Mutex<Vec<String>>>;

pub fn event_log() -> EventLog {
    Arc::new(Mutex::new(Vec::new()))
}

pub fn events(events: &EventLog) -> Vec<String> {
    events.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub async fn spawn_tts_stub(events: EventLog, speak_status: StatusCode) -> TestServer {
    let router = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(json!({
                    "ready": true,
                    "audio_out": "null",
                    "model_path": "/piper/en_US-amy-low.onnx",
                    "voice": "en_US-amy-low"
                }))
            }),
        )
        .route(
            "/speak",
            post(move |Json(body): Json<Value>| {
                let events = events.clone();
                async move {
                    let text = body
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    events
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(format!("tts:{text}"));

                    if speak_status.is_success() {
                        (
                            speak_status,
                            Json(json!({
                                "success": true,
                                "duration_ms": 12,
                                "audio_out": "null",
                                "voice": "en_US-amy-low",
                                "chars": text.chars().count()
                            })),
                        )
                    } else {
                        (
                            speak_status,
                            Json(json!({
                                "error": "playback_failed",
                                "message": "speaker unavailable"
                            })),
                        )
                    }
                }
            }),
        );

    spawn_server(router).await
}

pub async fn spawn_voice_resolver_stub(events: EventLog) -> TestServer {
    let router = Router::new()
        .route(
            "/health",
            get(|| async { (StatusCode::OK, Json(json!({ "ok": true }))) }),
        )
        .route(
            "/play",
            post({
                let events = events.clone();
                move |Json(_body): Json<Value>| {
                    let events = events.clone();
                    async move {
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push("resolver:play".to_string());
                        (
                            StatusCode::OK,
                            Json(json!({
                                "state": "playing",
                                "title": "Radio 4",
                                "tier": "tier2",
                                "source": "resolver-owned-playback"
                            })),
                        )
                    }
                }
            }),
        )
        .route(
            "/pause",
            post({
                let events = events.clone();
                move || {
                    let events = events.clone();
                    async move {
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push("resolver:pause".to_string());
                        (StatusCode::OK, Json(json!({ "state": "paused" })))
                    }
                }
            }),
        )
        .route(
            "/stop",
            post({
                let events = events.clone();
                move || {
                    let events = events.clone();
                    async move {
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push("resolver:stop".to_string());
                        (StatusCode::OK, Json(json!({ "state": "stopped" })))
                    }
                }
            }),
        )
        .route(
            "/state",
            get({
                let events = events.clone();
                move || {
                    let events = events.clone();
                    async move {
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push("resolver:state".to_string());
                        (
                            StatusCode::OK,
                            Json(json!({
                                "state": "playing",
                                "title": "Radio 4",
                                "source": "resolver-owned-playback"
                            })),
                        )
                    }
                }
            }),
        )
        .route(
            "/resolve",
            get({
                let events = events.clone();
                move || {
                    let events = events.clone();
                    async move {
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push("resolver:search".to_string());
                        (StatusCode::OK, "1. In Our Time\n2. More or Less\n")
                    }
                }
            }),
        );

    spawn_server(router).await
}

pub async fn spawn_rss_stub() -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind rss listener");
    let addr = listener.local_addr().expect("rss listener addr");
    let base_url = format!("http://{}", addr);
    let enclosure_url = format!("{}/episode.mp3", base_url);

    let router = Router::new()
        .route("/episode.mp3", get(|| async { (StatusCode::OK, "audio") }))
        .route(
            "/*path",
            get(move |Path(_path): Path<String>| {
                let enclosure_url = enclosure_url.clone();
                async move {
                    let rss = format!(
                        r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>In Our Time</title>
    <item>
      <title>Episode 1</title>
      <enclosure url="{}" type="audio/mpeg"/>
    </item>
  </channel>
</rss>"#,
                        enclosure_url
                    );
                    (StatusCode::OK, rss)
                }
            }),
        );
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve rss stub");
    });

    TestServer {
        base_url,
        task: std::sync::Arc::new(task),
    }
}

/// Voice resolver stub that returns 404 for a specific failing programme name.
pub async fn spawn_conditional_voice_resolver_stub(
    events: EventLog,
    fail_name: String,
) -> TestServer {
    let fail_name = Arc::new(fail_name);
    let router = Router::new()
        .route(
            "/health",
            get(|| async { (StatusCode::OK, Json(json!({ "ok": true }))) }),
        )
        .route(
            "/play",
            post({
                let events = events.clone();
                let fail_name = fail_name.clone();
                move |Json(body): Json<Value>| {
                    let events = events.clone();
                    let fail_name = fail_name.clone();
                    async move {
                        let name = body.get("name").and_then(Value::as_str).unwrap_or("");
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(format!("resolver:play:{}", name));
                        if name == *fail_name {
                            (
                                StatusCode::NOT_FOUND,
                                Json(json!({
                                    "error": {
                                        "kind": "unknown_entity",
                                        "message": format!("Unknown programme '{}'", name)
                                    }
                                })),
                            )
                        } else {
                            (
                                StatusCode::OK,
                                Json(json!({
                                    "state": "playing",
                                    "title": name,
                                    "tier": "tier2",
                                    "source": "resolver-owned-playback"
                                })),
                            )
                        }
                    }
                }
            }),
        )
        .route(
            "/pause",
            post(|| async { (StatusCode::OK, Json(json!({ "state": "paused" }))) }),
        )
        .route(
            "/stop",
            post(|| async { (StatusCode::OK, Json(json!({ "state": "stopped" }))) }),
        )
        .route(
            "/state",
            get({
                let events = events.clone();
                move || {
                    let events = events.clone();
                    async move {
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push("resolver:state".to_string());
                        (
                            StatusCode::OK,
                            Json(json!({
                                "state": "playing",
                                "title": "Radio 4",
                                "source": "resolver-owned-playback"
                            })),
                        )
                    }
                }
            }),
        )
        .route(
            "/resolve",
            get({
                let events = events.clone();
                move || {
                    let events = events.clone();
                    async move {
                        events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push("resolver:search".to_string());
                        (StatusCode::OK, "1. In Our Time\n2. More or Less\n")
                    }
                }
            }),
        );

    spawn_server(router).await
}

pub async fn spawn_orchestrator_with_options(
    resolver_url: String,
    dry_run: bool,
    tts_url: String,
    tts_enabled: bool,
) -> TestServer {
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url,
        socks_proxy: None,
        vm_ssh: None,
        dry_run,
        tts_url,
        tts_enabled,
        tts_timeout_secs: 2,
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
    };
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state);
    spawn_server(router).await
}

pub async fn spawn_orchestrator_with_dry_run(resolver_url: String, dry_run: bool) -> TestServer {
    spawn_orchestrator_with_options(
        resolver_url,
        dry_run,
        "http://127.0.0.1:8091".to_string(),
        false,
    )
    .await
}

pub async fn spawn_orchestrator(resolver_url: String) -> TestServer {
    spawn_orchestrator_with_dry_run(resolver_url, true).await
}

pub async fn json_get(base_url: &str, path: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .get(format!("{}{}", base_url, path))
        .send()
        .await
        .expect("GET response");
    let status = response.status();
    let body = response.json::<Value>().await.expect("GET json body");
    (status, body)
}

pub async fn json_post(base_url: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}{}", base_url, path))
        .json(&body)
        .send()
        .await
        .expect("POST response");
    let status = response.status();
    let body = response.json::<Value>().await.expect("POST json body");
    (status, body)
}

pub async fn multipart_listen(base_url: &str, wav: &[u8]) -> (StatusCode, Value) {
    let part = reqwest::multipart::Part::bytes(wav.to_vec())
        .file_name("sample.wav")
        .mime_str("audio/wav")
        .expect("wav mime");
    let form = reqwest::multipart::Form::new().part("file", part);

    let response = reqwest::Client::new()
        .post(format!("{}/listen", base_url))
        .multipart(form)
        .send()
        .await
        .expect("listen response");
    let status = response.status();
    let body = response.json::<Value>().await.expect("listen json body");
    (status, body)
}

pub async fn multipart_listen_with_source(
    base_url: &str,
    wav: &[u8],
    source: &str,
) -> (StatusCode, Value) {
    let part = reqwest::multipart::Part::bytes(wav.to_vec())
        .file_name("sample.wav")
        .mime_str("audio/wav")
        .expect("wav mime");
    let form = reqwest::multipart::Form::new()
        .part("file", part)
        .text("source", source.to_string());

    let response = reqwest::Client::new()
        .post(format!("{}/listen", base_url))
        .multipart(form)
        .send()
        .await
        .expect("listen response");
    let status = response.status();
    let body = response.json::<Value>().await.expect("listen json body");
    (status, body)
}
