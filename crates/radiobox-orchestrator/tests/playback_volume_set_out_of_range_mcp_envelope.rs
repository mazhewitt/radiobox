//! playback — MCP `playback_control` `volume_set` with a level above 10 is
//! refused before any resolver call, as a plain JSON envelope with no
//! `confirmation` slot anywhere.

mod mcp_contract_common;

use std::sync::{Arc, Mutex};

use axum::http::{StatusCode, Uri};
use axum::Router;
use serde_json::json;

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, spawn_server};

// spec: playback/out-of-range-level-via-mcp-returns-graceful-refusal-json-only
#[tokio::test]
async fn mcp_volume_set_level_twelve_refuses_without_resolver_call_and_no_confirmation() {
    let _guard = lock_env();

    // Resolver stub: records every path it is asked for, whatever the route.
    let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = hits.clone();
    let resolver = spawn_server(Router::new().fallback(move |uri: Uri| {
        let seen = seen.clone();
        async move {
            seen.lock().unwrap().push(uri.path().to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, "unexpected resolver call")
        }
    }))
    .await;
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.base_url.clone(), false).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "volume_set", "level": 12, "heard_text": "set volume 12" }),
    )
    .await;

    assert!(
        hits.lock().unwrap().is_empty(),
        "out-of-range volume_set must not call the resolver, got {:?}",
        hits.lock().unwrap()
    );
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "ok": true,
            "tool": "playback_control",
            "result": { "action": "volume_set", "status": "level_out_of_range" },
            "error": null,
        }),
        "envelope must be exactly the refusal shape"
    );
    assert!(body.get("confirmation").is_none(), "{body}");
    assert!(body["result"].get("confirmation").is_none(), "{body}");
}
