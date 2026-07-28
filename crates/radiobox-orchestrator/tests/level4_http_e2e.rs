use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::http;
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
        Golden {
            wav: "play-radio-4.wav",
        },
        Golden {
            wav: "play-radio-4-extra.wav",
        },
        Golden {
            wav: "put-on-in-our-time.wav",
        },
        Golden {
            wav: "play-desert-island-discs.wav",
        },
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

/// Serialises tests that mutate process-wide env vars.
///
/// It is ALSO load-bearing for `on_demand_rank_path_log_contract_is_unchanged`,
/// which asserts against a process-global tracing buffer that is never cleared:
/// holding this lock for a test's full duration is what stops two
/// ranking-touching tests interleaving their `rank_path=` lines into each
/// other's assertions. A future test that emits an `"on-demand ranked:"` event
/// without taking this lock would make that test flaky — take the lock.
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
                            "stream_url": "https://example.invalid/audio.m3u8"
                        }))
                    )
                }
            }),
        )
        ;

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

async fn spawn_ollama_stub(outcomes: Vec<StubOutcome>) -> TestServer {
    // Native `/api/chat` shape (post `tighten-voice-turn-latency-budget`).
    let queue = std::sync::Arc::new(Mutex::new(VecDeque::from(outcomes)));
    let router = Router::new()
        .route(
            "/api/chat",
            post(move |Json(_payload): Json<Value>| {
                let queue = queue.clone();
                async move {
                    let outcome = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();

                    match outcome {
                        Some(StubOutcome::ToolCall { name, arguments }) => (
                            StatusCode::OK,
                            Json(json!({
                                "message": {
                                    "role": "assistant",
                                    "tool_calls": [{
                                        "function": {
                                            "name": name,
                                            "arguments": arguments
                                        }
                                    }]
                                },
                                "done": true,
                                "done_reason": "stop"
                            })),
                        ),
                        Some(StubOutcome::Refusal) => (
                            StatusCode::OK,
                            Json(json!({
                                "message": {
                                    "role": "assistant",
                                    "content": "Sorry, I can't help with that."
                                },
                                "done": true,
                                "done_reason": "stop"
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

async fn spawn_orchestrator(resolver_url: String) -> TestServer {
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url,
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
        asr_url: "http://127.0.0.1:1".to_string(),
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
            name: "play_audio",
            arguments: json!({
                "name": "in our time",
                "heard_text": "put on in our time"
            }),
        },
        "play-desert-island-discs.wav" => StubOutcome::ToolCall {
            name: "play_audio",
            arguments: json!({
                "name": "Desert Island Discs",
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

    let vm = spawn_resolver_stub(true).await;
    let ollama = spawn_ollama_stub(expected_outcomes).await;

    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator(vm.base_url.clone()).await;

    let mut failures = Vec::new();
    for (golden, wav, snapshot) in fixtures {
        if let Err(message) =
            assert_one_fixture(&orchestrator.base_url, golden.wav, &wav, &snapshot).await
        {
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
        // A no-route refusal (the model replied with prose — no tool call) is a
        // graceful USER non-event, not an orchestrator fault: 200 OK, ok:false,
        // no tool, no error body, and a `no_speech` result.
        if status != StatusCode::OK {
            return Err(format!(
                "expected refusal HTTP 200, got {} with body {body}",
                status
            ));
        }
        if body.get("tool") != Some(&Value::Null) {
            return Err(format!("refusal should not include tool, got body {body}"));
        }
        if body.get("ok") != Some(&Value::Bool(false)) {
            return Err(format!("refusal should have ok=false, got body {body}"));
        }
        if body.pointer("/result/state") != Some(&Value::String("no_speech".to_string())) {
            return Err(format!(
                "refusal should have result.state=no_speech, got body {body}"
            ));
        }
        return Ok(());
    }

    if status != StatusCode::OK {
        return Err(format!(
            "expected HTTP 200, got {} with body {body}",
            status
        ));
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
    if result.get("stream_url").is_some() {
        return Err(format!("result must not expose stream_url, got {result}"));
    }
    if result.get("tts").is_some() {
        return Err(format!(
            "TTS diagnostic should be absent when disabled, got {result}"
        ));
    }

    // stream_url is no longer returned by the resolver-owns-playback design;
    // the expects_stream_url flag now asserts that the response includes state/source instead.
    if snapshot.expects_stream_url {
        let has_state = result.get("state").and_then(Value::as_str).is_some();
        if !has_state {
            return Err(format!(
                "expected result.state for {wav_name}, got {result}"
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
        "play_audio" => {
            let programme = result
                .get("programme")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !programme.eq_ignore_ascii_case(expected_entity) {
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

// ── Ranked on-demand tests ────────────────────────────────────────────────────

/// Spawn a resolver stub that handles the ranked on-demand endpoints.
/// `candidates_response` is what `/resolve/candidates` returns.
/// `play_chosen_status` controls whether `/play/chosen` succeeds.
async fn spawn_ranking_resolver_stub(candidates: Vec<Value>, play_chosen_ok: bool) -> TestServer {
    spawn_ranking_resolver_stub_counting(candidates, play_chosen_ok)
        .await
        .0
}

/// The same stub, plus a counter of `/play/chosen` calls.
///
/// Group 4's central claim is a NEGATIVE one — an ambiguous turn plays nothing —
/// and a status-code assertion cannot make it: a 404 would also be returned by a
/// turn that started playback and then failed to build its response body. The
/// counter is the observable that separates "did not play" from "did not
/// respond", and it is also what makes the fast-path regression (task 4.5)
/// assert a positive: `deterministic_clear` still calls it exactly once.
async fn spawn_counting_ranking_resolver_stub(
    candidates: Vec<Value>,
) -> (TestServer, std::sync::Arc<AtomicUsize>) {
    spawn_ranking_resolver_stub_counting(candidates, true).await
}

async fn spawn_ranking_resolver_stub_counting(
    candidates: Vec<Value>,
    play_chosen_ok: bool,
) -> (TestServer, std::sync::Arc<AtomicUsize>) {
    let plays = std::sync::Arc::new(AtomicUsize::new(0));
    let plays_for_route = plays.clone();
    let candidates = std::sync::Arc::new(candidates);
    let router = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(json!({
                    "vpn": { "connected": true, "detected_country": "GB", "last_check": "2026-04-27T12:00:00Z" },
                    "browser": { "running": true }
                }))
            }),
        )
        .route(
            "/resolve/candidates",
            post(move |Json(_body): Json<Value>| {
                let c = candidates.clone();
                async move {
                    Json(json!({ "query": "test", "candidates": *c }))
                }
            }),
        )
        .route(
            "/play/chosen",
            post(move || async move {
                plays_for_route.fetch_add(1, Ordering::SeqCst);
                if play_chosen_ok {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "state": "playing",
                            "title": "Desert Island Discs",
                            "source": "tier3",
                            "started_at": "2026-05-05T12:00:00Z"
                        })),
                    )
                } else {
                    (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "error": { "kind": "unknown_entity", "message": "not found" } })),
                    )
                }
            }),
        )
        // Keep the existing /resolve endpoint for non-on-demand calls
        .route(
            "/resolve",
            post(|| async {
                (StatusCode::OK, Json(json!({ "tier": "tier3", "title": "Fallback", "stream_url": "https://example.invalid/audio.m3u8" })))
            }),
        )
        .route("/play", post(|| async { Json(json!({ "state": "playing", "title": "Fallback", "source": "tier3" })) }))
        .route("/state", get(|| async { Json(json!({ "state": "playing" })) }));

    (spawn_server(router).await, plays)
}

/// Spawn an Ollama stub for ranking (returns a JSON index response).
/// The ranker uses the native `/api/chat` endpoint (with `think: false`), not
/// the OpenAI-compat one — see radiobox-voice/src/ranker.rs.
async fn spawn_ranking_ollama_stub(ranking_response: Value) -> TestServer {
    let ranking_response = std::sync::Arc::new(ranking_response);

    let router = Router::new()
        .route(
            "/api/chat",
            post(move |Json(_payload): Json<Value>| {
                let rr = ranking_response.clone();
                async move { (StatusCode::OK, Json((*rr).clone())) }
            }),
        )
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }));

    spawn_server(router).await
}

async fn spawn_ranking_orchestrator(resolver_url: String) -> TestServer {
    let state = ServerState::new(ranking_config(resolver_url)).expect("server state");
    spawn_server(http::router(state)).await
}

/// The ranked-on-demand orchestrator config, factored out so the WhatsApp
/// variant can override two fields rather than duplicate seventy.
fn ranking_config(resolver_url: String) -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url,
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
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
        asr_url: "http://127.0.0.1:1".to_string(),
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




/// `spawn_ranking_orchestrator`, plus the WhatsApp wiring the inbound route
/// needs (an allow-listed control group and a bridge to react/reply to).
async fn spawn_ranking_orchestrator_with_whatsapp(
    resolver_url: String,
    bridge_url: String,
    control_group_jid: &str,
) -> TestServer {
    let mut cfg = ranking_config(resolver_url);
    cfg.whatsapp_bridge_url = bridge_url;
    cfg.control_group_jid = control_group_jid.to_string();
    let state = ServerState::new(cfg).expect("server state");
    spawn_server(http::router(state)).await
}

/// A stub WhatsApp bridge that records `/api/react` and `/api/send` bodies.
async fn spawn_bridge_stub() -> (TestServer, std::sync::Arc<Mutex<Vec<Value>>>) {
    let reacts = std::sync::Arc::new(Mutex::new(Vec::new()));
    let for_route = reacts.clone();
    let router = Router::new()
        .route(
            "/api/react",
            post(move |Json(body): Json<Value>| {
                let calls = for_route.clone();
                async move {
                    calls.lock().unwrap_or_else(|e| e.into_inner()).push(body);
                    Json(json!({ "success": true, "message": "ok" }))
                }
            }),
        )
        .route(
            "/api/send",
            post(|Json(_b): Json<Value>| async {
                Json(json!({ "success": true, "message": "ok" }))
            }),
        );
    (spawn_server(router).await, reacts)
}

async fn post_say(base_url: &str, text: &str) -> (StatusCode, Value) {
    let resp = reqwest::Client::new()
        .post(format!("{base_url}/say"))
        .json(&json!({ "text": text }))
        .send()
        .await
        .expect("say request");
    let status = resp.status();
    let body = resp.json::<Value>().await.expect("say json body");
    (status, body)
}

async fn post_mcp_play_audio(base_url: &str, programme: &str) -> (StatusCode, Value) {
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base_url}/mcp/tools/play_audio"))
        .json(&json!({ "name": programme, "heard_text": format!("play {programme}") }))
        .send()
        .await
        .expect("mcp request");
    let status = resp.status();
    let body = resp.json::<Value>().await.expect("mcp json body");
    (status, body)
}

#[tokio::test]
async fn ranking_deterministic_clear_picks_without_llm() {
    let _guard = lock_env();

    // Scores are the resolver's canonical values (exact match 1.0, no overlap 0.0);
    // the orchestrator applies its thresholds to them verbatim.
    let candidates = vec![
        json!({ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/series/b006qnmr", "score": 1.0 }),
        json!({ "programme_id": "b006qptc", "title": "Today", "href": "/sounds/series/b006qptc", "score": 0.0 }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    // Ollama stub should NOT be called for a clear deterministic match
    // We use a ranking stub that would fail if called
    let ollama = spawn_ranking_ollama_stub(json!({"message": {"role": "assistant", "content": "{\"index\": null, \"reason\": \"should not be called\"}"}, "done": true})).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "Desert Island Discs").await;

    assert_eq!(status, StatusCode::OK, "expected 200, got {status}: {body}");
    assert_eq!(body.get("ok"), Some(&Value::Bool(true)), "body: {body}");
    let result = body.get("result").expect("result field");
    assert_eq!(
        result.get("programme").and_then(Value::as_str),
        Some("Desert Island Discs")
    );
}

#[tokio::test]
async fn ranking_ambiguous_resolved_by_llm() {
    let _guard = lock_env();

    // "PM" is ambiguous — two plausible resolver scores with no MARGIN lead
    let candidates = vec![
        json!({ "programme_id": "m001n1q3", "title": "PM", "href": "/sounds/play/m001n1q3", "score": 0.8 }),
        json!({ "programme_id": "m001n2p4", "title": "PM with Eddie Mair", "href": "/sounds/play/m001n2p4", "score": 0.7 }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    // LLM picks index 0
    let ollama = spawn_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"PM is the main programme\"}"},
        "done": true
    })).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("RADIOBOX_RANK_HIGH_CONFIDENCE", "0.99"); // force LLM path
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "PM").await;

    assert_eq!(status, StatusCode::OK, "expected 200, got {status}: {body}");
    assert_eq!(body.get("ok"), Some(&Value::Bool(true)));
}

#[tokio::test]
async fn ranking_llm_returns_none_gives_404() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "m001n1q3", "title": "PM", "href": "/sounds/play/m001n1q3", "score": 0.8 }),
        json!({ "programme_id": "b000yyyy", "title": "PM Classics", "href": "/sounds/series/b000yyyy", "score": 0.7 }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    // LLM says null
    let ollama = spawn_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": null, \"reason\": \"none match\"}"},
        "done": true
    }))
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("RADIOBOX_RANK_HIGH_CONFIDENCE", "0.99");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "definitely not a show").await;

    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "expected 404, got {status}: {body}"
    );
    assert_eq!(body.get("ok"), Some(&Value::Bool(false)));
}

/// **Renamed and inverted at group 4** (was
/// `ranking_ollama_unreachable_falls_back_to_deterministic`). It asserted the
/// blind play this change removes: a 0.41 candidate played exactly like a 1.0
/// one because *something* cleared `MIN_PLAUSIBLE`, and that is the path that
/// served *Farming Today* for "the today programme" for a month.
///
/// The assertion that matters is not the status code — it is that **nothing was
/// played**. A test that only checked for a 404 would still pass if the
/// orchestrator started playback and then failed to build a response, so this
/// counts calls to the resolver's `/play/chosen`.
#[tokio::test]
async fn ranking_ollama_unreachable_plays_nothing_and_asks_instead() {
    let _guard = lock_env();

    // Two candidates both carrying plausible resolver scores.
    let candidates = vec![
        json!({ "programme_id": "m001n1q3", "title": "PM", "href": "/sounds/play/m001n1q3", "score": 0.8 }),
        json!({ "programme_id": "b000yyyy", "title": "PM News", "href": "/sounds/series/b000yyyy", "score": 0.7 }),
    ];
    let (resolver, plays) = spawn_counting_ranking_resolver_stub(candidates).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("RADIOBOX_RANK_HIGH_CONFIDENCE", "0.99");
    // Point at an unreachable Ollama.
    env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "pm").await;

    assert_eq!(
        plays.load(Ordering::SeqCst),
        0,
        "the no-opinion path played a candidate the box had no opinion about"
    );
    // …and on a surface that cannot ask, that means a refusal.
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "expected 404 (nothing played, nowhere to ask), got {status}: {body}"
    );
    assert_eq!(body.get("ok"), Some(&Value::Bool(false)));
}

/// The same "nothing played" assertion for the *other* trigger: a sound-alike
/// the LLM ranker picked — an `llm_ranked` turn, the ranker demonstrably alive.
#[tokio::test]
async fn ranking_phonetic_pick_plays_nothing_even_when_the_llm_chose_it() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "p02nrss1", "title": "More or Less", "href": "/sounds/brand/p02nrss1", "score": 0.5, "phonetic": true }),
        json!({ "programme_id": "b006qk11", "title": "Less Ordinary", "href": "/sounds/series/b006qk11", "score": 0.45 }),
    ];
    let (resolver, plays) = spawn_counting_ranking_resolver_stub(candidates).await;
    let ollama = spawn_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"closest match\"}"},
        "done": true
    }))
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, _body) = post_mcp_play_audio(&orchestrator.base_url, "moral less").await;

    assert_eq!(
        plays.load(Ordering::SeqCst),
        0,
        "a sound-alike played without anyone saying yes (design D6)"
    );
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ── Channels that cannot ask must refuse, not report success ─────────────────
//
// `/say` and the WhatsApp inbound fan-out both build a `SkillOutcome` and DROP
// `follow_up` — neither file mentions the field. On WhatsApp that was worse than
// a no-op: `dispatch_and_fanout` treats any `Ok(outcome)` as success and reacts
// ▶️, so an unhonoured question would have become a "played" checkmark followed
// by silence — an affirmative success signal for a turn that played nothing and
// asked nothing. Strictly worse than the blind play this change removes.
//
// Both drive "play the news", which `BbcSkill`'s closed generic-BBC vocabulary
// claims by REGEX — so the turn reaches `dispatch_audio` with no LLM extraction
// call, and the only Ollama call in the turn is the ranker's, which is
// deliberately left unreachable to trigger the no-opinion path.

/// Candidates that force the no-opinion path: both plausible, neither a clear
/// winner, so the ranker is consulted and its absence produces `Ambiguous`.
fn ambiguous_news_candidates() -> Vec<Value> {
    vec![
        json!({ "programme_id": "p02nq0gn", "title": "Global News Podcast", "href": "/sounds/brand/p02nq0gn", "score": 0.6 }),
        json!({ "programme_id": "b006qptc", "title": "Newshour", "href": "/sounds/brand/b006qptc", "score": 0.5 }),
    ]
}

#[tokio::test]
async fn say_refuses_an_ambiguous_on_demand_turn_rather_than_returning_a_dropped_window() {
    let _guard = lock_env();

    let (resolver, plays) = spawn_counting_ranking_resolver_stub(ambiguous_news_candidates()).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("RADIOBOX_RANK_HIGH_CONFIDENCE", "0.99");
    env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_say(&orchestrator.base_url, "play the news").await;

    assert_eq!(
        plays.load(Ordering::SeqCst),
        0,
        "the no-opinion path played on /say"
    );
    // The user-observable part: NOT a success. Before this fix `/say` returned
    // `{"ok":true,"result":{"clarify":true,…}}` — a 200 for a turn in which
    // nothing played and no question was ever asked.
    assert_ne!(
        status,
        StatusCode::OK,
        "/say reported success for a question it silently dropped: {body}"
    );
    assert_eq!(body.get("ok"), Some(&Value::Bool(false)), "body: {body}");
    assert!(
        body.pointer("/result/clarify").is_none(),
        "an unhonoured clarify payload leaked to the caller as a result: {body}"
    );
}

#[tokio::test]
async fn whatsapp_reacts_with_a_cross_not_a_play_when_the_turn_can_only_ask() {
    let _guard = lock_env();

    let (resolver, plays) = spawn_counting_ranking_resolver_stub(ambiguous_news_candidates()).await;
    let (bridge, reacts) = spawn_bridge_stub().await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("RADIOBOX_RANK_HIGH_CONFIDENCE", "0.99");
    env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let orchestrator = spawn_ranking_orchestrator_with_whatsapp(
        resolver.base_url.clone(),
        bridge.base_url.clone(),
        "allowed@g.us",
    )
    .await;

    let resp = reqwest::Client::new()
        .post(format!("{}/whatsapp/inbound", orchestrator.base_url))
        .json(&json!({
            "chat_jid": "allowed@g.us",
            "sender_jid": "alice@s.whatsapp.net",
            "message_id": "AMBIG1",
            "text": "play the news",
            "timestamp": "2026-07-28T14:23:11Z",
        }))
        .send()
        .await
        .expect("inbound request");
    // The bridge is acked immediately; the fan-out is detached, so poll for it.
    assert_eq!(resp.status(), StatusCode::OK);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let seen = reacts.lock().unwrap_or_else(|e| e.into_inner()).len();
        if seen >= 1 || std::time::Instant::now() > deadline {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let seen = reacts.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(seen.len(), 1, "expected exactly one reaction: {seen:?}");
    assert_eq!(seen[0]["message_id"].as_str(), Some("AMBIG1"));
    // ❌, not ▶️. This is the whole blocking bug: a question the channel cannot
    // ask was being reported to the user as a played programme.
    assert_eq!(
        seen[0]["emoji"].as_str(),
        Some("\u{274c}"),
        "WhatsApp reported success for a turn that played nothing and asked nothing"
    );
    assert_eq!(
        plays.load(Ordering::SeqCst),
        0,
        "the no-opinion path played on the WhatsApp channel"
    );
}

/// Task 4.5, the load-bearing regression: the fast path stays fast and silent.
/// A deterministic-clear turn must play immediately, with no ranker call and no
/// window — it is the overwhelming majority of correct turns, and the README's
/// "fast paths are preserved" promise is about exactly this.
#[tokio::test]
async fn ranking_deterministic_clear_still_plays_immediately_and_asks_nothing() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/series/b006qnmr", "score": 1.0 }),
        json!({ "programme_id": "b006qptc", "title": "Today", "href": "/sounds/series/b006qptc", "score": 0.0 }),
    ];
    let (resolver, plays) = spawn_counting_ranking_resolver_stub(candidates).await;
    // An Ollama that would 500 if consulted: the fast path must not consult it.
    let ollama = spawn_ranking_ollama_stub(json!({ "error": "should not be called" })).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) =
        post_mcp_play_audio(&orchestrator.base_url, "Desert Island Discs").await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        plays.load(Ordering::SeqCst),
        1,
        "the fast path stopped playing — it must never route through a confirmation"
    );
    assert_eq!(
        body["result"]["chosen_programme_id"].as_str(),
        Some("b006qnmr")
    );
}

#[tokio::test]
async fn ranking_below_floor_with_llm_declining_returns_404() {
    let _guard = lock_env();

    // A populated set where every score sits below MIN_PLAUSIBLE no longer
    // short-circuits to a refusal: it now reaches the LLM (below_min_plausible),
    // which declines here (index: null) → 404. (`low_confidence` is reserved for the
    // empty-list case, covered separately.) The candidates deliberately carry NO
    // `score` field — a resolver deployed before scores shipped must read as 0.0
    // (rollout tolerance), landing in exactly this below-floor path.
    let candidates = vec![
        json!({ "programme_id": "b000aaaa", "title": "Saturday Kitchen", "href": "/sounds/play/b000aaaa" }),
        json!({ "programme_id": "b000bbbb", "title": "Gardeners Question Time", "href": "/sounds/play/b000bbbb" }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    let ollama = spawn_ranking_ollama_stub(
        json!({"message": {"role": "assistant", "content": "{\"index\": null}"}, "done": true}),
    )
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    // Query "pm" has no token overlap with the candidates
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "pm").await;

    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "expected 404, got {status}: {body}"
    );
    assert_eq!(body.get("ok"), Some(&Value::Bool(false)));
}

#[tokio::test]
async fn ranking_flag_off_uses_existing_path() {
    // When RADIOBOX_ON_DEMAND_RANKING is not set, the old path should be used
    let _guard = lock_env();
    // Ensure ranking is off
    std::env::remove_var("RADIOBOX_ON_DEMAND_RANKING");

    let candidates = vec![
        json!({ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/series/b006qnmr" }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    let ollama = spawn_ranking_ollama_stub(json!({})).await;

    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    // dry_run orchestrator uses existing path — just test it doesn't crash
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;
    let (status, _body) = post_mcp_play_audio(&orchestrator.base_url, "Desert Island Discs").await;
    // dry_run always succeeds for on_demand
    assert_eq!(status, StatusCode::OK);
}

/// The Ten Years After Brexit incident, end to end (resolver-side fix): four
/// "Politically" results carry episode-aware titles and the resolver's canonical
/// symmetric scores (the Economy episode covers all query tokens but carries an
/// extra title token → 6/7 ≈ 0.857; the Union episode 4/7 ≈ 0.571). Neither is a
/// margin-clear deterministic winner, so the plausible episode pair goes to the
/// LLM, which picks the Economy episode — and the set is never refused. This is
/// the regression guard for the live failure.
#[tokio::test]
async fn ranking_episode_aware_titles_pick_correct_episode() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "m002y10k", "title": "Politically", "href": "/sounds/brand/m002y10k", "score": 0.0 }),
        json!({ "programme_id": "m002xjkx", "title": "Politically — Ten Years After Brexit — 1. The Economy", "href": "/sounds/play/m002xjkx", "score": 0.857 }),
        json!({ "programme_id": "m00249zx", "title": "More episodes of Politically", "href": "/sounds/brand/m00249zx", "score": 0.0 }),
        json!({ "programme_id": "m002xjr4", "title": "Politically — Ten Years After Brexit — 2. The Union", "href": "/sounds/play/m002xjr4", "score": 0.571 }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    // The LLM sees the plausible subset [Economy, Union] (score-descending) and
    // picks index 0 → m002xjkx.
    let ollama = spawn_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"the economy episode\"}"},
        "done": true
    }))
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(
        &orchestrator.base_url,
        "Ten Years After Brexit 1. The Economy",
    )
    .await;

    assert_eq!(status, StatusCode::OK, "expected 200, got {status}: {body}");
    assert_eq!(body.get("ok"), Some(&Value::Bool(true)), "body: {body}");
    let result = body.get("result").expect("result field");
    assert_eq!(
        result.get("chosen_programme_id").and_then(Value::as_str),
        Some("m002xjkx"),
        "must select the Economy episode, body: {body}"
    );
}

/// The orchestrator-side half of the fix in isolation: even if every candidate
/// title is brand-only (token-overlap 0, below MIN_PLAUSIBLE) — the exact live
/// failure mode — the set is sent to the LLM rather than refused, and the LLM's
/// pick plays. This is what previously produced rank_path: low_confidence + ❌.
#[tokio::test]
async fn ranking_below_floor_reaches_llm_and_plays() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "m002y10k", "title": "Politically", "href": "/sounds/brand/m002y10k", "score": 0.0 }),
        json!({ "programme_id": "m002xjkx", "title": "Politically", "href": "/sounds/play/m002xjkx", "score": 0.0 }),
        json!({ "programme_id": "m002xjr4", "title": "Politically", "href": "/sounds/play/m002xjr4", "score": 0.0 }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    // The full set reaches the LLM (nothing cleared the floor); it picks index 1.
    let ollama = spawn_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": 1, \"reason\": \"the economy episode\"}"},
        "done": true
    }))
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(
        &orchestrator.base_url,
        "Ten Years After Brexit 1. The Economy",
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "below-floor set must reach the LLM and play, got {status}: {body}"
    );
    assert_eq!(body.get("ok"), Some(&Value::Bool(true)));
    let result = body.get("result").expect("result field");
    assert_eq!(
        result.get("chosen_programme_id").and_then(Value::as_str),
        Some("m002xjkx"),
        "LLM-chosen episode must play, body: {body}"
    );
}

/// `low_confidence` is now reserved for the empty candidate list — the search found
/// nothing, so there is genuinely nothing to rank. Refused without the LLM.
#[tokio::test]
async fn ranking_empty_candidate_list_returns_404() {
    let _guard = lock_env();

    let resolver = spawn_ranking_resolver_stub(vec![], true).await;
    // If the LLM were consulted it would pick index 0 — assert it is NOT.
    let ollama = spawn_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"should not be called\"}"},
        "done": true
    }))
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "anything at all").await;

    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "empty list must 404, got {status}: {body}"
    );
    assert_eq!(body.get("ok"), Some(&Value::Bool(false)));
}

/// Safety-critical path end to end: Ollama is unreachable AND nothing cleared
/// MIN_PLAUSIBLE (brand-only titles, query scores 0). The box MUST refuse
/// (`fallback_low_confidence`) — never blind-play a weakly-scored candidate.
/// The orchestrator never recomputes deterministic scores: a deliberately
/// "wrong" stub score must drive the decision. The query is "pm" and the
/// stub inverts reality — a title with zero token overlap carries 0.95 while
/// the exact-title "PM" carries 0.05. If any orchestrator-side scoring
/// survived, "PM" would win (or the LLM would be consulted); instead the
/// mis-scored candidate is deterministic-clear and plays.
#[tokio::test]
async fn ranking_consumes_resolver_scores_verbatim_never_recomputes() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "b111aaaa", "title": "Completely Unrelated Gardening Hour", "href": "/sounds/play/b111aaaa", "score": 0.95 }),
        json!({ "programme_id": "b006qskw", "title": "PM", "href": "/sounds/brand/b006qskw", "score": 0.05 }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    // If the LLM is wrongly consulted it declines → 404, failing the 200 below.
    let ollama = spawn_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": null, \"reason\": \"should not be called\"}"},
        "done": true
    }))
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "pm").await;

    assert_eq!(status, StatusCode::OK, "expected 200, got {status}: {body}");
    assert_eq!(body.get("ok"), Some(&Value::Bool(true)));
    let result = body.get("result").expect("result field");
    assert_eq!(
        result.get("chosen_programme_id").and_then(Value::as_str),
        Some("b111aaaa"),
        "the stub score, not any recomputed score, must drive the decision; body: {body}"
    );
}

#[tokio::test]
async fn ranking_ollama_unreachable_below_floor_returns_404() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "m002y10k", "title": "Politically", "href": "/sounds/brand/m002y10k", "score": 0.0 }),
        json!({ "programme_id": "m002xjkx", "title": "Politically", "href": "/sounds/play/m002xjkx", "score": 0.0 }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    // Unreachable Ollama → transport error in the below-floor branch.
    env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(
        &orchestrator.base_url,
        "Ten Years After Brexit 1. The Economy",
    )
    .await;

    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "must refuse, never blind-play, got {status}: {body}"
    );
    assert_eq!(body.get("ok"), Some(&Value::Bool(false)));
}

// ─────────────────────────────────────────────────────────────────────────────
// The `rank_path` log contract (resolution-verdict-and-confirm, groups 2–3)
//
// These `tracing::info!` events are not just for humans: the NAS Loki/Grafana
// stack queries them by value. `deploy/nas/loki-grafana/grafana/provisioning/
// alerting/rank-fallback.yml` computes a ratio over the `rank_path` failure set,
// the on-demand ranking dashboard panels and value-mappings key on the same
// strings, and both `content-resolution` and `log-aggregation` enumerate them in
// SHALL text. A reworded message or a dropped field stays green in every other
// test and goes dark in Grafana, so the emitted events are pinned here by
// assertion rather than by care.
//
// Group 3 renamed `fallback_deterministic` → `fallback_no_opinion` and added the
// orthogonal `confirm_trigger` attribute. Breaking this test is the *mechanism*
// that stops that rename landing without the NAS stack moving in the same step:
// `deploy/nas/loki-grafana/` (alert YAML, dashboard JSON, README fire drill) was
// updated together with these expectations.
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct CaptureWriter(std::sync::Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
    type Writer = CaptureWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Install (once per test binary) a global subscriber that captures every INFO
/// event into a shared buffer.
fn log_capture() -> std::sync::Arc<Mutex<Vec<u8>>> {
    static CAPTURE: OnceLock<std::sync::Arc<Mutex<Vec<u8>>>> = OnceLock::new();
    CAPTURE
        .get_or_init(|| {
            let buf = std::sync::Arc::new(Mutex::new(Vec::new()));
            let subscriber = tracing_subscriber::fmt()
                .with_writer(CaptureWriter(buf.clone()))
                .with_ansi(false)
                .with_max_level(tracing::Level::INFO)
                .finish();
            // Another test may have installed one first; capture is best-effort
            // only in that (currently impossible) case, and the assertions below
            // would fail loudly rather than silently pass.
            let _ = tracing::subscriber::set_global_default(subscriber);
            buf
        })
        .clone()
}

fn captured_logs() -> String {
    let buf = log_capture();
    let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
    String::from_utf8_lossy(&guard).into_owned()
}

/// Every `rank_path` value the on-demand path is allowed to emit, derived from
/// `on_demand.rs` (`deterministic_clear`, `low_confidence`) and
/// `classify_llm_outcome` (the other five). The NAS alert's failure set and the
/// dashboard's value-mapping are written against exactly this list.
const SHIPPED_RANK_PATHS: [&str; 7] = [
    "deterministic_clear",
    "low_confidence",
    "llm_ranked",
    "llm_none",
    "llm_invalid",
    "fallback_no_opinion",
    "fallback_low_confidence",
];

/// Every `confirm_trigger` value the on-demand path is allowed to emit. This is a
/// SECOND, orthogonal closed set: the NAS alert's ratio is computed over
/// `SHIPPED_RANK_PATHS` only and must never see a confirmation reason, because a
/// phonetic confirm fires on turns where the ranker was demonstrably alive.
const SHIPPED_CONFIRM_TRIGGERS: [&str; 3] = ["no_opinion", "phonetic", "none"];

fn on_demand_log_lines(haystack: &str) -> String {
    haystack
        .lines()
        .filter(|l| l.contains("on-demand ranked:"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[track_caller]
fn assert_logged_once(haystack: &str, expected: &str) {
    let hits = haystack.lines().filter(|l| l.contains(expected)).count();
    assert_eq!(
        hits,
        1,
        "expected exactly one captured log line containing:\n  {expected}\n\
         got {hits}. Captured on-demand lines were:\n{}",
        on_demand_log_lines(haystack)
    );
}

enum RankOllama {
    Responds(Value),
    Unreachable,
}

/// Run one ranked on-demand turn end to end against stubs, with the log capture
/// installed. Caller holds the env lock.
async fn run_ranked_turn(
    candidates: Vec<Value>,
    ollama: RankOllama,
    high_confidence: Option<&str>,
    query: &str,
) -> (StatusCode, Value) {
    let _ = log_capture();
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    if let Some(hc) = high_confidence {
        env.set("RADIOBOX_RANK_HIGH_CONFIDENCE", hc);
    }
    let _ollama_server = match ollama {
        RankOllama::Responds(response) => {
            let stub = spawn_ranking_ollama_stub(response).await;
            env.set("OLLAMA_BASE_URL", &stub.base_url);
            Some(stub)
        }
        RankOllama::Unreachable => {
            env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");
            None
        }
    };

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    post_mcp_play_audio(&orchestrator.base_url, query).await
}

#[tokio::test]
async fn on_demand_rank_path_log_contract_is_unchanged() {
    let _guard = lock_env();

    // Each scenario uses a unique query so its line is attributable in a buffer
    // shared with every other test in this binary.

    // ── deterministic_clear ───────────────────────────────────────────────────
    let (status, _) = run_ranked_turn(
        vec![
            json!({ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/series/b006qnmr", "score": 1.0 }),
            json!({ "programme_id": "b006qptc", "title": "Today", "href": "/sounds/series/b006qptc", "score": 0.0 }),
        ],
        RankOllama::Responds(json!({"message": {"role": "assistant", "content": "{\"index\": null}"}, "done": true})),
        None,
        "logcontract deterministic",
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // ── low_confidence ────────────────────────────────────────────────────────
    let (status, _) = run_ranked_turn(
        vec![],
        RankOllama::Responds(
            json!({"message": {"role": "assistant", "content": "{\"index\": 0}"}, "done": true}),
        ),
        None,
        "logcontract empty",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ── llm_ranked ────────────────────────────────────────────────────────────
    let (status, _) = run_ranked_turn(
        vec![
            json!({ "programme_id": "m001n1q3", "title": "PM", "href": "/sounds/play/m001n1q3", "score": 0.8 }),
            json!({ "programme_id": "b000yyyy", "title": "PM News", "href": "/sounds/series/b000yyyy", "score": 0.7 }),
        ],
        RankOllama::Responds(json!({
            "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"PM is the main programme\"}"},
            "done": true
        })),
        Some("0.99"),
        "logcontract llm ranked",
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // ── llm_none ──────────────────────────────────────────────────────────────
    let (status, _) = run_ranked_turn(
        vec![
            json!({ "programme_id": "m001n1q3", "title": "PM", "href": "/sounds/play/m001n1q3", "score": 0.8 }),
            json!({ "programme_id": "b000yyyy", "title": "PM News", "href": "/sounds/series/b000yyyy", "score": 0.7 }),
        ],
        RankOllama::Responds(json!({
            "message": {"role": "assistant", "content": "{\"index\": null, \"reason\": \"none match\"}"},
            "done": true
        })),
        Some("0.99"),
        "logcontract llm none",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ── llm_invalid (an out-of-range index) ───────────────────────────────────
    let (status, _) = run_ranked_turn(
        vec![
            json!({ "programme_id": "m001n1q3", "title": "PM", "href": "/sounds/play/m001n1q3", "score": 0.8 }),
            json!({ "programme_id": "b000yyyy", "title": "PM News", "href": "/sounds/series/b000yyyy", "score": 0.7 }),
        ],
        RankOllama::Responds(json!({
            "message": {"role": "assistant", "content": "{\"index\": 99, \"reason\": \"out of range\"}"},
            "done": true
        })),
        Some("0.99"),
        "logcontract llm invalid",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ── llm_ranked on a phonetic pick (confirm_trigger, rank_path unchanged) ──
    // The ranker was reached, answered and picked — an LLM-branch SUCCESS — and
    // the turn still wants confirming because the candidate was matched by sound.
    // `rank_path` must stay `llm_ranked` so the NAS alert's denominator does not
    // move; the reason rides on `confirm_trigger` instead.
    let (status, _) = run_ranked_turn(
        vec![
            json!({ "programme_id": "p02nrss1", "title": "More or Less", "href": "/sounds/brand/p02nrss1", "score": 0.5, "phonetic": true }),
            json!({ "programme_id": "b006qk11", "title": "Less Ordinary", "href": "/sounds/series/b006qk11", "score": 0.45 }),
        ],
        RankOllama::Responds(json!({
            "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"closest match\"}"},
            "done": true
        })),
        None,
        "logcontract phonetic confirm",
    )
    .await;
    // **Changed at group 4, and this is the change.** Through group 3 an
    // `Ambiguous` verdict still played its pick and this read 200. It no longer
    // plays: on the voice path the turn opens a `PickFrom` window, and on THIS
    // path — the MCP tool surface, which has no window and no user to ask — an
    // unanswerable question is a refusal, never a blind play.
    //
    // The pinned log substrings below are deliberately untouched. The event still
    // records the SELECTION, which still happened, and its `confirm_trigger`
    // still says why the selection was not played unconfirmed — which is exactly
    // the distinction the attribute was added to carry.
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a sound-alike must not play unconfirmed, and the MCP surface cannot ask"
    );

    // ── fallback_no_opinion (the rename of fallback_deterministic) ────────────
    let (status, _) = run_ranked_turn(
        vec![
            json!({ "programme_id": "m001n1q3", "title": "PM", "href": "/sounds/play/m001n1q3", "score": 0.8 }),
            json!({ "programme_id": "b000yyyy", "title": "PM News", "href": "/sounds/series/b000yyyy", "score": 0.7 }),
        ],
        RankOllama::Unreachable,
        Some("0.99"),
        "logcontract fallback no opinion",
    )
    .await;
    // Changed at group 4 for the same reason as the phonetic scenario above: the
    // Ollama-unreachable path stopped blind-playing `subset[0]`. The log line is
    // unchanged.
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ── fallback_low_confidence ───────────────────────────────────────────────
    let (status, _) = run_ranked_turn(
        vec![
            json!({ "programme_id": "m002y10k", "title": "Politically", "href": "/sounds/brand/m002y10k", "score": 0.0 }),
            json!({ "programme_id": "m002xjkx", "title": "Politically", "href": "/sounds/play/m002xjkx", "score": 0.0 }),
        ],
        RankOllama::Unreachable,
        None,
        "logcontract fallback low confidence",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let logs = captured_logs();

    // Message text, field names, field ORDER and field values, all in one
    // contiguous substring per event — a reworded message, a renamed or dropped
    // field, or a changed label breaks the match.
    assert_logged_once(
        &logs,
        r#"on-demand ranked: deterministic clear rank_path="deterministic_clear" chosen_programme_id=b006qnmr chosen_title=Desert Island Discs score=1.0 query=logcontract deterministic"#,
    );
    assert_logged_once(
        &logs,
        r#"on-demand ranked: low confidence — empty candidate list rank_path="low_confidence" query=logcontract empty candidate_count=0"#,
    );
    assert_logged_once(
        &logs,
        r#"on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id=m001n1q3 chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger="none" llm_reason=Some("PM is the main programme") ollama_err=None query=logcontract llm ranked"#,
    );
    // The phonetic confirm: same `rank_path`, a different `confirm_trigger`.
    assert_logged_once(
        &logs,
        r#"on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id=p02nrss1 chosen_title=More or Less chosen_index=0 below_min_plausible=false confirm_trigger="phonetic" llm_reason=Some("closest match") ollama_err=None query=logcontract phonetic confirm"#,
    );
    assert_logged_once(
        &logs,
        r#"on-demand ranked: refused as unknown_entity rank_path="llm_none" below_min_plausible=false ollama_err=None query=logcontract llm none"#,
    );
    assert_logged_once(
        &logs,
        r#"on-demand ranked: refused as unknown_entity rank_path="llm_invalid" below_min_plausible=false ollama_err=None query=logcontract llm invalid"#,
    );
    // The two Ollama-unreachable paths carry a transport error string that is not
    // reproducible verbatim, so they are pinned up to it, plus the trailing query.
    assert_logged_once(
        &logs,
        r#"on-demand ranked: candidate selected rank_path="fallback_no_opinion" chosen_programme_id=m001n1q3 chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger="no_opinion" llm_reason=None ollama_err=Some("#,
    );
    assert_logged_once(&logs, r#"query=logcontract fallback no opinion"#);
    assert_logged_once(
        &logs,
        r#"on-demand ranked: refused as unknown_entity rank_path="fallback_low_confidence" below_min_plausible=true ollama_err=Some("#,
    );
    assert_logged_once(&logs, r#"query=logcontract fallback low confidence"#);

    // …and no *other* `rank_path` value is emitted anywhere in this binary's run.
    // A new label added without updating the NAS alert and dashboard fails here.
    for value in field_values(&logs, "rank_path") {
        assert!(
            SHIPPED_RANK_PATHS.contains(&value.as_str()),
            "unexpected rank_path {value:?} — the NAS alerting rule and the \
             on-demand ranking dashboard only know {SHIPPED_RANK_PATHS:?}"
        );
    }

    // The same closure over the orthogonal dimension. In particular, this is what
    // fails if a confirmation reason is ever expressed as a `rank_path`: the value
    // would have to be added to SHIPPED_RANK_PATHS above, which is the set the
    // `log-aggregation` alert's ratio membership is specified over in SHALL text.
    for value in field_values(&logs, "confirm_trigger") {
        assert!(
            SHIPPED_CONFIRM_TRIGGERS.contains(&value.as_str()),
            "unexpected confirm_trigger {value:?} — only {SHIPPED_CONFIRM_TRIGGERS:?} \
             are shipped"
        );
        assert!(
            !SHIPPED_RANK_PATHS.contains(&value.as_str()),
            "confirm_trigger {value:?} collides with a rank_path value — the two \
             dimensions must stay disjoint so the NAS ranker-health ratio cannot \
             move as a side effect of a confirmation"
        );
    }
}

/// Every quoted value of `field` appearing in `haystack`, e.g. `rank_path="x"`.
fn field_values(haystack: &str, field: &str) -> Vec<String> {
    let needle = format!("{field}=\"");
    let mut out = Vec::new();
    for line in haystack.lines() {
        let mut rest = line;
        while let Some(at) = rest.find(&needle) {
            rest = &rest[at + needle.len()..];
            out.push(rest.split('"').next().unwrap_or_default().to_string());
        }
    }
    out
}

/// Task 3.6 — the ranker prompt never learns that a candidate was a sound-alike.
///
/// `ranking.rs` documents that `phonetic` MUST NOT be surfaced to the ranker
/// prompt. Through group 2 that held only vacuously, because nothing read the flag
/// at all. Group 3 reads it, so the claim is now real and needs pinning: the ranker
/// must judge titles, and telling it "this one was a mishearing" would leak the
/// confirmation policy into the ranking decision — the model would start avoiding
/// exactly the candidates the confirmation exists to double-check.
///
/// This is the same guarantee `content-resolution` already ships for the `source`
/// tier annotation ("a server-side tier annotation … NOT serialised into the
/// orchestrator's ranker prompt"), asserted against the real HTTP body the
/// orchestrator sends to Ollama rather than against a hand-built prompt.
#[tokio::test]
async fn ranker_prompt_never_mentions_the_phonetic_flag() {
    let _guard = lock_env();

    let candidates = vec![
        json!({ "programme_id": "p02nrss1", "title": "More or Less", "href": "/sounds/brand/p02nrss1", "score": 0.5, "phonetic": true }),
        json!({ "programme_id": "b006qk11", "title": "Less Ordinary", "href": "/sounds/series/b006qk11", "score": 0.45, "phonetic": false }),
    ];
    let resolver = spawn_ranking_resolver_stub(candidates, true).await;
    let (ollama, captured) = spawn_capturing_ranking_ollama_stub(json!({
        "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"closest match\"}"},
        "done": true
    }))
    .await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_ranking_orchestrator(resolver.base_url.clone()).await;
    let (status, body) = post_mcp_play_audio(&orchestrator.base_url, "moral less").await;
    // 404 from group 4 onward: the ranker picked a `phonetic: true` candidate, so
    // the turn asks rather than plays, and the MCP surface has no way to ask. The
    // status is incidental to this test — what matters is that the ranker WAS
    // called (asserted below) and what it was shown.
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");

    let request = captured
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .expect("the ranker must have been called");

    // The prompt is exactly the `messages` contents; everything else in the body
    // is transport (`stream: false`, `think: false`, options…) and is not prompt.
    let prompt: String = request
        .get("messages")
        .and_then(Value::as_array)
        .expect("messages array")
        .iter()
        .filter_map(|m| m.get("content").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        prompt.contains("More or Less") && prompt.contains("Less Ordinary"),
        "sanity: both candidate titles should be in the prompt:\n{prompt}"
    );
    assert!(
        !prompt.to_lowercase().contains("phonetic"),
        "the `phonetic` field name leaked into the ranker prompt:\n{prompt}"
    );
    // No boolean token that could only have come from serialising the flag. The
    // system prompt and the numbered title list contain neither word today, so any
    // occurrence is a leak rather than a coincidence.
    for token in ["true", "false"] {
        assert!(
            !prompt.to_lowercase().contains(token),
            "a `{token}` token attributable to the phonetic flag leaked into the \
             ranker prompt:\n{prompt}"
        );
    }
}

/// Like [`spawn_ranking_ollama_stub`], but records the request body so a test can
/// assert on the prompt the orchestrator actually sent.
async fn spawn_capturing_ranking_ollama_stub(
    ranking_response: Value,
) -> (TestServer, std::sync::Arc<Mutex<Option<Value>>>) {
    let ranking_response = std::sync::Arc::new(ranking_response);
    let captured: std::sync::Arc<Mutex<Option<Value>>> =
        std::sync::Arc::new(Mutex::new(None));
    let sink = captured.clone();

    let router = Router::new()
        .route(
            "/api/chat",
            post(move |Json(payload): Json<Value>| {
                let rr = ranking_response.clone();
                let sink = sink.clone();
                async move {
                    *sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(payload);
                    (StatusCode::OK, Json((*rr).clone()))
                }
            }),
        )
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }));

    (spawn_server(router).await, captured)
}
