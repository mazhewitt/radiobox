//! Spoken response — a direct MCP `play_live_radio` call (non-dry-run, TTS
//! enabled) delegates playback to the resolver's `/play` and never speaks.

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use mcp_contract_common::{
    event_log, events, json_post, lock_env, spawn_orchestrator_with_options, spawn_tts_stub,
    spawn_voice_resolver_stub,
};

// spec: spoken-response/mcp-client-starts-playback-without-speaking
#[tokio::test]
async fn mcp_play_live_radio_delegates_to_resolver_play_without_speaking() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    // dry_run=false so the resolver really is called; tts_enabled=true is
    // RADIOBOX_TTS_ENABLED=true.
    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;

    // Standard JSON envelope.
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    assert!(body["result"].is_object(), "envelope carries a result: {body}");
    assert!(body["error"].is_null(), "no error on success: {body}");
    assert!(body["result"].get("tts").is_none());

    let seen = events(&log);
    // Delegated to resolver /play.
    assert!(
        seen.iter().any(|e| e == "resolver:play"),
        "resolver /play was not called: {seen:?}"
    );
    // tts.speak never called.
    assert!(
        !seen.iter().any(|e| e.starts_with("tts:")),
        "MCP tool call must not speak: {seen:?}"
    );
}
