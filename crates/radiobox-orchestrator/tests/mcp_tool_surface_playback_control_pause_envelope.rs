//! MCP tool surface — `playback_control` `pause` while a BBC stream is
//! playing delegates to the resolver's `/pause` and returns the success
//! envelope with `result.state == "paused"`.

mod mcp_contract_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use mcp_contract_common::{
    json_get, json_post, lock_env, spawn_orchestrator_with_dry_run, spawn_server,
};
use radiobox_orchestrator::resolve::contracts::contract;

// spec: mcp-tool-surface/playback-control-pauses-an-in-flight-stream
#[tokio::test]
async fn mcp_playback_control_pause_delegates_to_resolver_and_returns_paused_envelope() {
    let _guard = lock_env();

    let pause_hits = Arc::new(AtomicUsize::new(0));
    let hits = pause_hits.clone();
    let resolver = spawn_server(
        Router::new()
            .route(
                "/state",
                get(|| async { Json(contract("state/playing-live")) }),
            )
            .route(
                "/pause",
                post(move || {
                    let hits = hits.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(contract("state/paused"))
                    }
                }),
            ),
    )
    .await;
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.base_url.clone(), false).await;

    // WHEN the resolver is currently playing (BBC is the default provider).
    let (status, now_playing) = json_get(&resolver.base_url, "/state").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(now_playing["state"], "playing");

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "pause", "heard_text": "pause" }),
    )
    .await;

    assert_eq!(
        pause_hits.load(Ordering::SeqCst),
        1,
        "pause must delegate to the resolver's /pause exactly once: {body}"
    );
    assert_eq!(status, StatusCode::OK, "pause must return 200: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "{body}");
    assert_eq!(body["tool"], "playback_control", "{body}");
    assert_eq!(body["result"]["state"], "paused", "{body}");
    assert_eq!(body["error"], Value::Null, "{body}");
}
