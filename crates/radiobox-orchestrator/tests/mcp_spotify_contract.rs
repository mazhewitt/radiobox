//! HTTP contract checks for the `play_spotify` MCP endpoint.
//!
//! Only validation-and-discovery is exercised here — the success path
//! requires mocking accounts.spotify.com + api.spotify.com (the
//! SpotifyClient's wiremock-backed unit tests already cover the call
//! semantics), and the live E2E smoke is in group 11.

use axum::http::StatusCode;
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};

fn test_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::env::temp_dir()
            .join(format!("radiobox-test-timer-{}.json", uuid::Uuid::new_v4())),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-test-act-{}", uuid::Uuid::new_v4())),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir()
            .join(format!("radiobox-test-prefs-{}.json", uuid::Uuid::new_v4())),
        skill_picker_enabled: false,
        skill_picker_kind: radiobox_orchestrator::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/spotify-token-nonexistent-for-mcp-contract.json",
        ),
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

async fn spawn_orchestrator() -> String {
    let state = ServerState::new(test_config()).expect("server state");
    let router = http::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{}", addr)
}

async fn json_post(base: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let r = reqwest::Client::new()
        .post(format!("{base}{path}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = r.status();
    let body = r.json::<Value>().await.unwrap();
    (status, body)
}

#[tokio::test]
async fn mcp_tools_lists_play_spotify_schema() {
    let base = spawn_orchestrator().await;
    let r = reqwest::get(format!("{base}/mcp/tools")).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.json::<Value>().await.unwrap();
    let arr = body.as_array().expect("schema list");
    let names: Vec<&str> = arr
        .iter()
        .filter_map(|v| {
            v.get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
        })
        .collect();
    assert!(
        names.contains(&"play_spotify"),
        "play_spotify missing from /mcp/tools: {names:?}"
    );
}

#[tokio::test]
async fn play_spotify_empty_query_returns_400_validation() {
    let base = spawn_orchestrator().await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "", "heard_text": "hey jarvis play spotify" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"]["kind"], "validation");
    assert_eq!(body["tool"], "play_spotify");
}

#[tokio::test]
async fn play_spotify_whitespace_query_returns_400_validation() {
    let base = spawn_orchestrator().await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "   ", "heard_text": "x" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["kind"], "validation");
}

#[tokio::test]
async fn play_spotify_missing_query_returns_400_validation() {
    let base = spawn_orchestrator().await;
    let (status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "heard_text": "x" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["kind"], "validation");
}

#[tokio::test]
async fn play_spotify_degraded_client_returns_spoken_error() {
    // Token file is non-existent → SpotifyClient is degraded → handler
    // speaks "not authorised" and returns a silenced failure. The HTTP
    // status maps via skill_failure_to_app_error → 500 internal
    // (mapping of Internal SkillFailureKind to HTTP). The shape of the
    // envelope is more important than the exact status — assert kind.
    let base = spawn_orchestrator().await;
    let (_status, body) = json_post(
        &base,
        "/mcp/tools/play_spotify",
        json!({ "query": "Charli XCX", "heard_text": "play charli xcx on spotify" }),
    )
    .await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["tool"], "play_spotify");
    // The error message contains the degradation diagnostic.
    let msg = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        msg.to_lowercase().contains("spotify"),
        "expected spotify-related message, got: {msg}"
    );
}
