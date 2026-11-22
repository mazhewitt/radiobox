//! MCP contract — error envelope shapes (validation, unknown_entity,
//! upstream_unreachable) and orchestrator survival under upstream failure.

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use mcp_contract_common::{
    json_get, json_post, lock_env, multipart_listen, spawn_ollama_stub, spawn_orchestrator,
    spawn_orchestrator_with_dry_run, spawn_resolver_stub, EnvGuard,
};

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

// spec: mcp-tool-surface/ollama-is-unreachable-when-listen-is-called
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
