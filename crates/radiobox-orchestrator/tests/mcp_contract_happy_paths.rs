//! MCP contract — happy-path tool dispatch (play_live_radio, play_audio,
//! search_bbc_sounds, playback_control, now_playing).

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use mcp_contract_common::{
    event_log, events, json_get, json_post, lock_env, spawn_ollama_stub, spawn_orchestrator,
    spawn_orchestrator_with_options, spawn_resolver_stub, spawn_rss_stub, spawn_tts_stub, EnvGuard,
};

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

    assert_eq!(
        status,
        StatusCode::OK,
        "non-curated brand should be accepted by play_audio: {body}"
    );
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("play_audio".to_string()));
}
