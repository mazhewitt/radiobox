//! MCP contract — tool-schemas discovery and health endpoint reachability.

mod mcp_contract_common;

use axum::http::StatusCode;
use radiobox_common::skill_prompts::default_intent_tools;
use serde_json::Value;

use mcp_contract_common::{
    json_get, lock_env, spawn_ollama_stub, spawn_orchestrator, spawn_resolver_stub, EnvGuard,
};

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
