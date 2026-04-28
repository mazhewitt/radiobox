use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use axum::extract::Path;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http;
use radiobox_orchestrator::playback::PlaybackTarget;
use radiobox_orchestrator::server::ServerState;
use serde::Deserialize;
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

#[derive(Debug, Clone)]
struct Golden {
    wav: &'static str,
}

fn golden_set() -> Vec<Golden> {
    vec![
        Golden { wav: "play-radio-4.wav" },
        Golden { wav: "play-radio-4-extra.wav" },
        Golden { wav: "put-on-in-our-time.wav" },
        Golden { wav: "play-desert-island-discs.wav" },
        Golden {
            wav: "set-a-timer-for-10-minutes.wav",
        },
    ]
}

#[derive(Debug, Clone, Deserialize)]
struct Snapshot {
    #[serde(default)]
    expected_tool: Option<String>,
    #[serde(default)]
    expected_entity: Option<String>,
    #[serde(default)]
    expects_stream_url: bool,
    #[serde(default)]
    expect_refusal: bool,
}

fn manifest_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn snapshot_path(wav: &str) -> std::path::PathBuf {
    let stem = wav.strip_suffix(".wav").expect("wav suffix");
    manifest_dir().join(format!("tests/fixtures/level4/{stem}.snapshot.toml"))
}

fn sounds_dir() -> std::path::PathBuf {
    manifest_dir().join("../../sounds")
}

fn load_snapshot(wav: &str) -> Snapshot {
    let path = snapshot_path(wav);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("missing snapshot for {wav} at {}: {e}", path.display()));
    toml::from_str(&raw).unwrap_or_else(|e| panic!("invalid snapshot for {wav}: {e}"))
}

fn load_wav(wav: &str) -> Vec<u8> {
    let path = sounds_dir().join(wav);
    std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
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

#[derive(Clone)]
enum StubOutcome {
    ToolCall {
        name: &'static str,
        arguments: Value,
    },
    Refusal,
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

async fn spawn_vm_service_stub(healthy: bool) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind vm-service listener");
    let addr = listener.local_addr().expect("vm-service listener addr");
    let base_url = format!("http://{}", addr);
    let hls_url = format!("{}/stream.m3u8", base_url);

    let router = Router::new()
        .route(
            "/stream.m3u8",
            get(|| async { (StatusCode::OK, "#EXTM3U\n") }),
        )
        .route(
            "/*.mpd",
            get(|| async {
                (StatusCode::OK, "<?xml version=\"1.0\"?><MPD/>")
            }),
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
                        Json(json!({"error": "vm-service unhealthy"})),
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
            "/resolve/on-demand",
            get(|| async {
                Json(json!({
                    "title": "Desert Island Discs",
                    "id": "urn:bbc:programmes:example",
                    "vpid": "p0123456",
                    "url": "https://www.bbc.co.uk/sounds/play/p0123456"
                }))
            }),
        )
        .route(
            "/evaluate",
            post(move || {
                let hls_url = hls_url.clone();
                async move {
                    Json(json!({
                        "result": {
                            "status": 200,
                            "body": {
                                "media": [
                                    {
                                        "connection": [
                                            { "transferFormat": "hls", "href": hls_url }
                                        ]
                                    }
                                ]
                            }
                        }
                    }))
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
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve vm-service stub");
    });

    TestServer {
        base_url,
        task: std::sync::Arc::new(task),
    }
}

async fn spawn_rss_stub() -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind rss listener");
    let addr = listener.local_addr().expect("rss listener addr");
    let base_url = format!("http://{}", addr);
    let enclosure_url = format!("{}/episode.mp3", base_url);

    let router = Router::new()
        .route(
            "/episode.mp3",
            get(|| async { (StatusCode::OK, "audio") }),
        )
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

async fn spawn_ollama_stub(outcomes: Vec<StubOutcome>) -> TestServer {
    let queue = std::sync::Arc::new(Mutex::new(VecDeque::from(outcomes)));
    let router = Router::new()
        .route(
            "/v1/chat/completions",
            post(move |Json(payload): Json<Value>| {
                let queue = queue.clone();
                async move {
                    let has_audio = payload
                        .get("messages")
                        .and_then(|v| v.get(1))
                        .and_then(|v| v.get("content"))
                        .and_then(|v| v.get(0))
                        .and_then(|v| v.get("input_audio"))
                        .and_then(|v| v.get("data"))
                        .and_then(Value::as_str)
                        .is_some();

                    if !has_audio {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "missing audio payload"})),
                        );
                    }

                    let outcome = queue
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .pop_front();

                    match outcome {
                        Some(StubOutcome::ToolCall { name, arguments }) => {
                            let arguments = serde_json::to_string(&arguments)
                                .expect("tool arguments should be valid JSON");
                            (
                                StatusCode::OK,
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
                                })),
                            )
                        }
                        Some(StubOutcome::Refusal) => (
                            StatusCode::OK,
                            Json(json!({
                                "choices": [
                                    {
                                        "message": {
                                            "content": "Sorry, I can't help with that."
                                        }
                                    }
                                ]
                            })),
                        ),
                        None => (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "unexpected extra request"})),
                        ),
                    }
                }
            }),
        )
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        );

    spawn_server(router).await
}

async fn spawn_orchestrator(vm_service_url: String) -> TestServer {
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        vm_service_url,
        socks_proxy: None,
        vm_ssh: None,
        playback_target: PlaybackTarget::DryRun,
    };
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state);
    spawn_server(router).await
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

fn expected_stub_outcome(wav: &str) -> StubOutcome {
    match wav {
        "play-radio-4.wav" => StubOutcome::ToolCall {
            name: "play_live_radio",
            arguments: json!({
                "station": "Radio 4",
                "heard_text": "play radio 4"
            }),
        },
        "play-radio-4-extra.wav" => StubOutcome::ToolCall {
            name: "play_live_radio",
            arguments: json!({
                "station": "Radio 4 Extra",
                "heard_text": "play radio 4 extra"
            }),
        },
        "put-on-in-our-time.wav" => StubOutcome::ToolCall {
            name: "play_podcast",
            arguments: json!({
                "podcast": "in our time",
                "heard_text": "put on in our time"
            }),
        },
        "play-desert-island-discs.wav" => StubOutcome::ToolCall {
            name: "play_programme",
            arguments: json!({
                "programme": "Desert Island Discs",
                "heard_text": "play desert island discs"
            }),
        },
        "set-a-timer-for-10-minutes.wav" => StubOutcome::Refusal,
        other => panic!("unsupported golden wav: {other}"),
    }
}

#[tokio::test]
async fn level4_http_e2e_golden_wavs_match_snapshot_contract() {
    let _guard = lock_env();

    let mut expected_outcomes = Vec::new();
    let mut fixtures = Vec::new();
    for golden in golden_set() {
        let wav_name = golden.wav;
        let wav_bytes = load_wav(golden.wav);
        expected_outcomes.push(expected_stub_outcome(golden.wav));
        let snapshot = load_snapshot(wav_name);
        fixtures.push((golden, wav_bytes, snapshot));
    }

    let vm = spawn_vm_service_stub(true).await;
    let rss = spawn_rss_stub().await;
    let ollama = spawn_ollama_stub(expected_outcomes).await;

    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_RSS_BASE_URL", &rss.base_url);
    env.set("RADIOBOX_LIVE_DASH_BASE_URL", &vm.base_url);

    let orchestrator = spawn_orchestrator(vm.base_url.clone()).await;

    let mut failures = Vec::new();
    for (golden, wav, snapshot) in fixtures {
        if let Err(message) = assert_one_fixture(&orchestrator.base_url, golden.wav, &wav, &snapshot).await {
            failures.push(format!("[{}] {message}", golden.wav));
        }
    }

    assert!(
        failures.is_empty(),
        "level4 HTTP e2e failures:\n - {}",
        failures.join("\n - ")
    );
}

async fn assert_one_fixture(
    orchestrator_base_url: &str,
    wav_name: &str,
    wav: &[u8],
    snapshot: &Snapshot,
) -> Result<(), String> {
    let (status, body) = multipart_listen(orchestrator_base_url, wav).await;

    if snapshot.expect_refusal {
        if status != StatusCode::INTERNAL_SERVER_ERROR {
            return Err(format!(
                "expected refusal HTTP 500, got {} with body {body}",
                status
            ));
        }
        if body.get("tool") != Some(&Value::Null) {
            return Err(format!("refusal should not include tool, got body {body}"));
        }
        if body.get("ok") != Some(&Value::Bool(false)) {
            return Err(format!("refusal should have ok=false, got body {body}"));
        }
        return Ok(());
    }

    if status != StatusCode::OK {
        return Err(format!("expected HTTP 200, got {} with body {body}", status));
    }

    if body.get("ok") != Some(&Value::Bool(true)) {
        return Err(format!("expected ok=true, got body {body}"));
    }

    let expected_tool = snapshot
        .expected_tool
        .as_deref()
        .ok_or_else(|| "snapshot missing expected_tool".to_string())?;
    if body.get("tool") != Some(&Value::String(expected_tool.to_string())) {
        return Err(format!(
            "tool mismatch for {wav_name}: expected {expected_tool:?}, got {:?}",
            body.get("tool")
        ));
    }

    let result = body
        .get("result")
        .ok_or_else(|| format!("missing result object in body {body}"))?;

    if snapshot.expects_stream_url {
        let has_stream_url = result
            .get("stream_url")
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        if !has_stream_url {
            return Err(format!(
                "expected non-empty result.stream_url for {wav_name}, got {result}"
            ));
        }
    }

    let expected_entity = snapshot
        .expected_entity
        .as_deref()
        .ok_or_else(|| "snapshot missing expected_entity".to_string())?;

    match expected_tool {
        "play_live_radio" => {
            if result.get("station_id") != Some(&Value::String(expected_entity.to_string())) {
                return Err(format!(
                    "station_id mismatch for {wav_name}: expected {expected_entity:?}, got {:?}",
                    result.get("station_id")
                ));
            }
        }
        "play_podcast" => {
            if result.get("podcast_id") != Some(&Value::String(expected_entity.to_string())) {
                return Err(format!(
                    "podcast_id mismatch for {wav_name}: expected {expected_entity:?}, got {:?}",
                    result.get("podcast_id")
                ));
            }
        }
        "play_programme" => {
            if result.get("programme") != Some(&Value::String(expected_entity.to_string())) {
                return Err(format!(
                    "programme mismatch for {wav_name}: expected {expected_entity:?}, got {:?}",
                    result.get("programme")
                ));
            }
        }
        other => {
            return Err(format!("unexpected expected_tool in snapshot: {other}"));
        }
    }

    Ok(())
}
