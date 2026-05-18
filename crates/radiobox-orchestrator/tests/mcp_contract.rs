use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::Path;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_common::skill_prompts::default_intent_tools;
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::http;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

#[derive(Clone)]
struct TestServer {
    base_url: String,
    task: std::sync::Arc<tokio::task::JoinHandle<()>>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn lock_env() -> std::sync::MutexGuard<'static, ()> {
    env_lock().lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct EnvGuard {
    prev: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    fn set(&mut self, key: &str, value: &str) {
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

async fn spawn_server(router: Router) -> TestServer {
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

async fn spawn_resolver_stub(healthy: bool) -> TestServer {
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
            "/playback/state",
            get(|| async {
                Json(json!({
                    "state": "playing",
                    "mediaTime": 3.2,
                    "duration": null,
                    "source": "https://example.invalid/audio.m3u8"
                }))
            }),
        )
        .route(
            "/playback/pause",
            post(|| async { Json(json!({ "state": "paused" })) }),
        )
        .route(
            "/playback/play",
            post(|| async { Json(json!({ "state": "playing" })) }),
        )
        .route(
            "/playback/stop",
            post(|| async { Json(json!({ "state": "stopped" })) }),
        )
        // /state is the resolver's playback state endpoint used by the
        // orchestrator's restart and now_playing paths (not /playback/state).
        .route(
            "/state",
            get(|| async {
                Json(json!({
                    "state": "playing",
                    "mediaTime": 10.0,
                    "duration": 3600.0,
                    "source": "https://example.invalid/audio.m3u8"
                    // No stationId → on-demand path
                }))
            }),
        )
        // /seek is used by the BBC restart path (on-demand: absolute 0, live: relative).
        .route(
            "/seek",
            post(|| async {
                Json(json!({ "ok": true, "position_s": 0 }))
            }),
        )
        // /volume/host is used by the BBC volume path.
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

async fn spawn_ollama_stub(healthy: bool) -> TestServer {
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
            "/v1/chat/completions",
            post(|| async {
                Json(json!({
                    "choices": [
                        {
                            "message": {
                                "tool_calls": [
                                    {
                                        "type": "function",
                                        "function": {
                                            "name": "play_live_radio",
                                            "arguments": "{\"station\":\"Radio 4\",\"heard_text\":\"play radio 4\"}"
                                        }
                                    }
                                ]
                            }
                        }
                    ]
                }))
            }),
        );

    spawn_server(router).await
}

async fn spawn_ollama_tool_stub(name: &'static str, arguments: Value) -> TestServer {
    let arguments = Arc::new(arguments);
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/v1/chat/completions",
            post(move || {
                let arguments = arguments.clone();
                async move {
                    let arguments =
                        serde_json::to_string(arguments.as_ref()).expect("tool args JSON");
                    Json(json!({
                        "choices": [
                            {
                                "message": {
                                    "tool_calls": [
                                        {
                                            "type": "function",
                                            "function": {
                                                "name": name,
                                                "arguments": arguments
                                            }
                                        }
                                    ]
                                }
                            }
                        ]
                    }))
                }
            }),
        );

    spawn_server(router).await
}

async fn spawn_ollama_prose_stub(reply: &'static str) -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/v1/chat/completions",
            post(move || async move {
                Json(json!({
                    "choices": [
                        {
                            "message": {
                                "role": "assistant",
                                "content": reply
                            }
                        }
                    ]
                }))
            }),
        );

    spawn_server(router).await
}

type EventLog = Arc<Mutex<Vec<String>>>;

fn event_log() -> EventLog {
    Arc::new(Mutex::new(Vec::new()))
}

fn events(events: &EventLog) -> Vec<String> {
    events.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

async fn spawn_tts_stub(events: EventLog, speak_status: StatusCode) -> TestServer {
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

async fn spawn_voice_resolver_stub(events: EventLog) -> TestServer {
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

async fn spawn_rss_stub() -> TestServer {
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
async fn spawn_conditional_voice_resolver_stub(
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
        .route("/pause", post(|| async { (StatusCode::OK, Json(json!({ "state": "paused" }))) }))
        .route("/stop", post(|| async { (StatusCode::OK, Json(json!({ "state": "stopped" }))) }))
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

async fn spawn_orchestrator_with_options(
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
    };
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state);
    spawn_server(router).await
}

async fn spawn_orchestrator_with_dry_run(resolver_url: String, dry_run: bool) -> TestServer {
    spawn_orchestrator_with_options(
        resolver_url,
        dry_run,
        "http://127.0.0.1:8091".to_string(),
        false,
    )
    .await
}

async fn spawn_orchestrator(resolver_url: String) -> TestServer {
    spawn_orchestrator_with_dry_run(resolver_url, true).await
}

async fn json_get(base_url: &str, path: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .get(format!("{}{}", base_url, path))
        .send()
        .await
        .expect("GET response");
    let status = response.status();
    let body = response.json::<Value>().await.expect("GET json body");
    (status, body)
}

async fn json_post(base_url: &str, path: &str, body: Value) -> (StatusCode, Value) {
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

async fn multipart_listen(base_url: &str, wav: &[u8]) -> (StatusCode, Value) {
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

async fn multipart_listen_with_source(base_url: &str, wav: &[u8], source: &str) -> (StatusCode, Value) {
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

#[tokio::test]
async fn mcp_tools_schema_matches_common_source() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let ollama = spawn_ollama_stub(true).await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_RSS_BASE_URL", "http://127.0.0.1:9");

    let orchestrator = spawn_orchestrator(vm.base_url.clone()).await;
    let (status, body) = json_get(&orchestrator.base_url, "/mcp/tools").await;

    assert_eq!(status, StatusCode::OK);
    let actual = serde_json::to_string(&body).expect("serialize actual");
    // /mcp/tools is exactly the aggregator's tool union — `play_spotify`
    // now lives inside `default_intent_tools` (ASR-degraded safety net,
    // see `feedback_add_play_spotify_to_aggregator`).
    let expected_tools = default_intent_tools();
    let expected = serde_json::to_string(&expected_tools).expect("serialize expected");
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn mcp_tool_happy_paths_return_ok_envelopes() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let ollama = spawn_ollama_stub(true).await;
    let rss = spawn_rss_stub().await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_RSS_BASE_URL", &rss.base_url);

    let orchestrator = spawn_orchestrator(vm.base_url.clone()).await;

    let (status, live) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(live["ok"], Value::Bool(true));
    assert_eq!(live["tool"], Value::String("play_live_radio".to_string()));

    let (status, audio) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({ "name": "in our time", "heard_text": "play in our time" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(audio["ok"], Value::Bool(true));
    assert_eq!(audio["tool"], Value::String("play_audio".to_string()));

    let (status, search) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/search_bbc_sounds",
        json!({ "query": "in our time", "heard_text": "search in our time" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(search["ok"], Value::Bool(true));
    assert_eq!(
        search["tool"],
        Value::String("search_bbc_sounds".to_string())
    );

    let (status, control) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "pause", "heard_text": "pause" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(control["ok"], Value::Bool(true));
    assert_eq!(
        control["tool"],
        Value::String("playback_control".to_string())
    );

    let (status, now_playing) = json_get(&orchestrator.base_url, "/mcp/tools/now_playing").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(now_playing["ok"], Value::Bool(true));
    assert_eq!(
        now_playing["tool"],
        Value::String("now_playing".to_string())
    );
}

#[tokio::test]
async fn direct_mcp_tools_do_not_call_tts_when_enabled() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let orchestrator = spawn_orchestrator_with_options(
        "http://127.0.0.1:9".to_string(),
        true,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, live) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(live["ok"], Value::Bool(true));
    assert!(live["result"].get("tts").is_none());

    let (status, control) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "pause", "heard_text": "pause" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(control["ok"], Value::Bool(true));
    assert!(control["result"].get("tts").is_none());
    assert!(events(&log).is_empty());
}

#[tokio::test]
async fn say_play_speaks_concurrently_with_resolver_and_attaches_tts_diagnostic() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    let result = body["result"].as_object().expect("result object");
    assert!(!result.contains_key("stream_url"));
    assert_eq!(
        result.get("state"),
        Some(&Value::String("playing".to_string()))
    );
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    // After concurrent-canned-confirm: TTS confirm and resolver /play run via
    // tokio::join!, so the wire ordering is non-deterministic. Assert that
    // both events occurred (the spec only requires `max(tts, resolve)` wall-
    // clock and both arms running to completion).
    let mut got = events(&log);
    got.sort();
    assert_eq!(
        got,
        vec![
            "resolver:play".to_string(),
            "tts:Playing BBC Radio 4".to_string(),
        ]
    );
}

#[tokio::test]
async fn say_tts_failure_is_diagnostic_not_command_failure() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::INTERNAL_SERVER_ERROR).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(
        body["result"]["state"],
        Value::String("playing".to_string())
    );
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(false));
    assert_eq!(
        body["result"]["tts"]["error"]["kind"],
        Value::String("playback_failed".to_string())
    );
    // Concurrent execution via tokio::join! — order is non-deterministic.
    let mut got = events(&log);
    got.sort();
    assert_eq!(
        got,
        vec![
            "resolver:play".to_string(),
            "tts:Playing BBC Radio 4".to_string(),
        ]
    );
}

#[tokio::test]
async fn say_post_action_and_typed_error_paths_speak_when_enabled() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "search_bbc_sounds",
        json!({ "query": "in our time", "heard_text": "search in our time" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "search in our time" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["tool"], Value::String("search_bbc_sounds".to_string()));
    assert!(body["result"].get("stream_url").is_none());
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert_eq!(
        events(&log),
        vec![
            "resolver:search".to_string(),
            "tts:I found BBC Sounds results for in our time".to_string()
        ]
    );
    drop(env);

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Station Xyzzy", "heard_text": "play station xyzzy" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Station Xyzzy" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(
        body["error"]["kind"],
        Value::String("unknown_entity".to_string())
    );
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert_eq!(
        events(&log),
        vec!["tts:Sorry, I could not find that BBC audio.".to_string()]
    );
}

#[tokio::test]
async fn listen_wakeword_no_toolcall_stays_silent_even_when_tts_is_enabled() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_prose_stub("Sorry, I didn\'t understand that.").await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        true,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = multipart_listen_with_source(
        &orchestrator.base_url,
        b"RIFFfakeWAVE",
        "wakeword",
    )
    .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(body["tool"], Value::Null);
    assert_eq!(body["result"], Value::Null);
    assert_eq!(body["error"]["kind"], Value::String("internal".to_string()));
    assert!(body["error"]["message"]
        .as_str()
        .expect("error message")
        .contains("model did not pick any tool"));
    assert!(events(&log).is_empty());
}

#[tokio::test]
async fn mcp_validation_errors_return_400() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let ollama = spawn_ollama_stub(true).await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator(vm.base_url.clone()).await;
    let client = reqwest::Client::new();

    let response = client
        .post(format!(
            "{}/mcp/tools/play_live_radio",
            orchestrator.base_url
        ))
        .body("")
        .send()
        .await
        .expect("empty-body response");
    let status = response.status();
    let body: Value = response.json().await.expect("empty-body json");
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["error"]["kind"],
        Value::String("validation".to_string())
    );

    let (status, missing_field) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "Radio 4" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        missing_field["error"]["kind"],
        Value::String("validation".to_string())
    );

    let (status, wrong_type) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": 42, "heard_text": "play radio 4" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        wrong_type["error"]["kind"],
        Value::String("validation".to_string())
    );
}

#[tokio::test]
async fn mcp_unknown_entity_returns_404() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let ollama = spawn_ollama_stub(true).await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    // Use dry_run=false so the orchestrator actually hits the resolver stub
    let orchestrator = spawn_orchestrator_with_dry_run(vm.base_url.clone(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "Station Xyzzy", "heard_text": "play xyzzy" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(
        body["error"]["kind"],
        Value::String("unknown_entity".to_string())
    );
}

#[tokio::test]
async fn upstream_unreachable_errors_are_typed_and_server_stays_alive() {
    let _guard = lock_env();

    let vm = "http://127.0.0.1:1".to_string();
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let orchestrator = spawn_orchestrator_with_dry_run(vm, false).await;

    let (status, vm_down) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({ "name": "Example Programme", "heard_text": "play example programme" }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        vm_down["error"]["kind"],
        Value::String("resolver_unreachable".to_string())
    );

    let (status, ollama_down) = multipart_listen(&orchestrator.base_url, b"RIFFfakeWAVE").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        ollama_down["error"]["kind"],
        Value::String("ollama_unreachable".to_string())
    );

    let (tools_status, _) = json_get(&orchestrator.base_url, "/mcp/tools").await;
    assert_eq!(tools_status, StatusCode::OK);
    let (health_status, _) = json_get(&orchestrator.base_url, "/health").await;
    assert_eq!(health_status, StatusCode::OK);
}

#[tokio::test]
async fn health_reports_dependency_reachability_without_failing_http() {
    let _guard = lock_env();

    let vm_up = spawn_resolver_stub(true).await;
    let vm_down = spawn_resolver_stub(false).await;
    let ollama_up = spawn_ollama_stub(true).await;
    let ollama_down = spawn_ollama_stub(false).await;

    // all-up
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama_up.base_url);
    let orchestrator_up = spawn_orchestrator(vm_up.base_url.clone()).await;
    let (status, body) = json_get(&orchestrator_up.base_url, "/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ollama"]["reachable"], Value::Bool(true));
    assert_eq!(body["resolver"]["reachable"], Value::Bool(true));
    drop(env);

    // ollama-down
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama_down.base_url);
    let orchestrator_ollama_down = spawn_orchestrator(vm_up.base_url.clone()).await;
    let (status, body) = json_get(&orchestrator_ollama_down.base_url, "/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ollama"]["reachable"], Value::Bool(false));
    assert_eq!(body["resolver"]["reachable"], Value::Bool(true));
    drop(env);

    // vm-down
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama_up.base_url);
    let orchestrator_vm_down = spawn_orchestrator(vm_down.base_url.clone()).await;
    let (status, body) = json_get(&orchestrator_vm_down.base_url, "/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ollama"]["reachable"], Value::Bool(true));
    assert_eq!(body["resolver"]["reachable"], Value::Bool(false));
}

/// 1.1 Programme(_) failure: no optimistic TTS, safe error speech, 404 unknown_entity
#[tokio::test]
async fn say_programme_failure_speaks_error_not_confirmation() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_conditional_voice_resolver_stub(
        log.clone(),
        "Unknown Podcast".to_string(),
    )
    .await;
    let ollama = spawn_ollama_tool_stub(
        "play_audio",
        json!({ "name": "Unknown Podcast", "heard_text": "play unknown podcast" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play unknown podcast" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(
        body["error"]["kind"],
        Value::String("unknown_entity".to_string())
    );
    assert_eq!(body["tool"], Value::String("play_audio".to_string()));
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert!(body["result"].get("tts_attempts").is_none());
    assert_eq!(
        events(&log),
        vec![
            "resolver:play:Unknown Podcast".to_string(),
            "tts:Sorry, I could not find that BBC audio.".to_string()
        ]
    );
}

/// 1.2 Optimistic live-radio failure: confirmation + error TTS, both diagnostics present
///
/// Uses a canonical station ID (bbc_radio_fourfm) that the voice library
/// resolves successfully, but the resolver /play endpoint returns 404.
#[tokio::test]
async fn say_live_radio_failure_speaks_both_confirmation_and_error() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    // Fail for bbc_radio_fourfm — a canonical station the voice layer can resolve
    let resolver = spawn_conditional_voice_resolver_stub(
        log.clone(),
        "bbc_radio_fourfm".to_string(),
    )
    .await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "bbc_radio_fourfm", "heard_text": "play bbc radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play BBC Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(
        body["error"]["kind"],
        Value::String("unknown_entity".to_string())
    );
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert!(body["result"]["tts_attempts"]["confirmation"]["success"] == Value::Bool(true));
    assert!(body["result"]["tts_attempts"]["error"]["success"] == Value::Bool(true));
    // Concurrent confirm + resolver via tokio::join!; the error utterance
    // happens strictly after both join arms return. Confirmation and resolver
    // can interleave in either order, but the error speech is always last.
    let got = events(&log);
    let error_idx = got
        .iter()
        .position(|e| e == "tts:Sorry, I could not find that BBC audio.")
        .expect("error utterance must be present");
    assert_eq!(error_idx, got.len() - 1, "error utterance must be last: {got:?}");
    let mut prefix: Vec<String> = got[..error_idx].to_vec();
    prefix.sort();
    assert_eq!(
        prefix,
        vec![
            "resolver:play:bbc_radio_fourfm".to_string(),
            "tts:Playing BBC Radio 4".to_string(),
        ]
    );
}

/// 1.3 Backward-compatible: no tts_attempts on single-attempt success
#[tokio::test]
async fn say_success_has_no_tts_attempts_only_tts_diagnostic() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert!(body["result"].get("tts_attempts").is_none());
}

/// 8.5 play_audio for a non-curated brand resolves via Tier 3
///
/// Uses dry_run=true so the orchestrator exercises its routing logic without
/// hitting a real resolver. Asserts that a brand NOT in the curated catalog
/// (e.g. "Saturday Kitchen") is accepted by `play_audio` and returns ok: true,
/// confirming the tool is not restricted to catalog-only brands.
#[tokio::test]
async fn play_audio_non_curated_brand_resolves_via_tier3() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_RSS_BASE_URL", "http://127.0.0.1:9");

    // dry_run=true: routing logic runs; actual resolver HTTP is skipped
    let orchestrator = spawn_orchestrator(vm.base_url.clone()).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({ "name": "Saturday Kitchen", "heard_text": "play saturday kitchen" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "non-curated brand should be accepted by play_audio: {body}");
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("play_audio".to_string()));
}

/// Volume up and down via MCP POST now route to the provider-aware volume
/// dispatch (task 8.3). Default provider is BBC; with dry_run=true the
/// resolver's host_volume dry-run path returns a synthetic result.
///
/// Replaces the former `mcp_playback_control_unsupported_actions_return_200`
/// test — volume_up / volume_down are fully wired (task 8.1 removed the
/// unsupported short-circuit).
#[tokio::test]
async fn mcp_playback_control_volume_returns_bbc_response() {
    let _guard = lock_env();

    // dry_run=true: host_volume dry-run path returns volume_percent and clamped.
    // No resolver process needed.
    let orchestrator = spawn_orchestrator("http://127.0.0.1:9".to_string()).await;

    for (action, heard) in [("volume_up", "louder"), ("volume_down", "quieter")] {
        let (status, body) = json_post(
            &orchestrator.base_url,
            "/mcp/tools/playback_control",
            json!({ "action": action, "heard_text": heard }),
        )
        .await;

        assert_eq!(
            status,
            StatusCode::OK,
            "action '{action}' must return 200: {body}"
        );
        assert_eq!(
            body["ok"],
            Value::Bool(true),
            "action '{action}' must have ok:true: {body}"
        );
        assert_eq!(
            body["tool"],
            Value::String("playback_control".to_string()),
            "action '{action}' wrong tool: {body}"
        );
        assert_eq!(
            body["result"]["action"],
            Value::String(action.to_string()),
            "action '{action}' result.action mismatch: {body}"
        );
        assert_eq!(
            body["result"]["provider"],
            Value::String("bbc".to_string()),
            "action '{action}' result.provider must be 'bbc': {body}"
        );
        // volume_percent and clamped must be present (from the dry-run resolver).
        assert!(
            body["result"]["volume_percent"].is_number(),
            "action '{action}' result.volume_percent must be a number: {body}"
        );
        assert!(
            body["result"]["clamped"].is_boolean(),
            "action '{action}' result.clamped must be a bool: {body}"
        );
        assert_eq!(
            body["error"],
            Value::Null,
            "action '{action}' error field must be null: {body}"
        );
    }
}

/// Next and Previous are now wired: when the current provider is BBC (the
/// default), they return a graceful refusal envelope with ok:true and
/// `result.status = "not_supported_for_provider"`. HTTP 200, no 502.
#[tokio::test]
async fn mcp_playback_control_skip_returns_bbc_refusal() {
    let _guard = lock_env();

    // dry_run=true: no resolver call needed — BBC skip refusal is in-process
    let orchestrator = spawn_orchestrator("http://127.0.0.1:9".to_string()).await;

    for action in ["next", "previous"] {
        let (status, body) = json_post(
            &orchestrator.base_url,
            "/mcp/tools/playback_control",
            json!({ "action": action, "heard_text": action }),
        )
        .await;

        assert_eq!(
            status,
            StatusCode::OK,
            "action '{action}' must return 200: {body}"
        );
        assert_eq!(
            body["ok"],
            Value::Bool(true),
            "action '{action}' must have ok:true: {body}"
        );
        assert_eq!(
            body["tool"],
            Value::String("playback_control".to_string()),
            "action '{action}' wrong tool: {body}"
        );
        assert_eq!(
            body["result"]["action"],
            Value::String(action.to_string()),
            "action '{action}' result.action mismatch: {body}"
        );
        assert_eq!(
            body["result"]["status"],
            Value::String("not_supported_for_provider".to_string()),
            "action '{action}' result.status must be 'not_supported_for_provider': {body}"
        );
        assert_eq!(
            body["result"]["provider"],
            Value::String("bbc".to_string()),
            "action '{action}' result.provider must be 'bbc': {body}"
        );
        assert_eq!(
            body["error"],
            Value::Null,
            "action '{action}' error field must be null: {body}"
        );
    }
}

/// Should-address 2(a): MCP restart path for BBC on-demand content.
///
/// The resolver stub's /state returns a playing on-demand item (no stationId).
/// The orchestrator should POST /seek with position_s=0 and return an envelope
/// with result.action=="restart", result.provider=="bbc", result.kind=="on_demand".
#[tokio::test]
async fn mcp_playback_control_restart_bbc_on_demand_returns_ok() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_RSS_BASE_URL", "http://127.0.0.1:9");

    // dry_run=false so the orchestrator actually calls the resolver stub.
    let orchestrator = spawn_orchestrator_with_dry_run(vm.base_url.clone(), false).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "restart", "heard_text": "restart" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "BBC on-demand restart must return 200: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "ok must be true: {body}");
    assert_eq!(
        body["tool"],
        Value::String("playback_control".to_string()),
        "wrong tool: {body}"
    );
    assert_eq!(
        body["result"]["action"],
        Value::String("restart".to_string()),
        "result.action must be restart: {body}"
    );
    assert_eq!(
        body["result"]["provider"],
        Value::String("bbc".to_string()),
        "result.provider must be bbc: {body}"
    );
    assert_eq!(
        body["result"]["kind"],
        Value::String("on_demand".to_string()),
        "result.kind must be on_demand: {body}"
    );
    assert_eq!(body["error"], Value::Null, "error must be null: {body}");
}

/// Should-address 2(b): MCP volume_up path for BBC content.
///
/// The resolver stub's /volume/host returns volume_percent=60, clamped=false.
/// The orchestrator should return an envelope with result.volume_percent==60
/// and result.clamped==false.
#[tokio::test]
async fn mcp_playback_control_volume_up_bbc_returns_resolver_volume() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;

    // dry_run=false so the orchestrator actually calls the resolver stub's /volume/host.
    let orchestrator = spawn_orchestrator_with_dry_run(vm.base_url.clone(), false).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "volume_up", "heard_text": "louder" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "BBC volume_up must return 200: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "ok must be true: {body}");
    assert_eq!(
        body["result"]["action"],
        Value::String("volume_up".to_string()),
        "result.action must be volume_up: {body}"
    );
    assert_eq!(
        body["result"]["provider"],
        Value::String("bbc".to_string()),
        "result.provider must be bbc: {body}"
    );
    assert_eq!(
        body["result"]["volume_percent"],
        Value::Number(60.into()),
        "result.volume_percent must be 60 (from stub): {body}"
    );
    assert_eq!(
        body["result"]["clamped"],
        Value::Bool(false),
        "result.clamped must be false: {body}"
    );
    assert_eq!(body["error"], Value::Null, "error must be null: {body}");
}