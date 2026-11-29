//! MCP contract — tool-schemas discovery and health endpoint reachability.

mod mcp_contract_common;

use axum::http::StatusCode;
use radiobox_common::skill_prompts::{default_intent_tools, mcp_only_tools};
use serde_json::Value;

use mcp_contract_common::{
    json_get, lock_env, spawn_ollama_stub, spawn_orchestrator, spawn_resolver_stub, EnvGuard,
};

// spec: mcp-tool-surface/schemas-served-match-the-schemas-shipped-to-gemma
// spec: speech-understanding/a-test-asserts-schema-parity-between-voice-bridge-and-mcp-surface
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
    // /mcp/tools is the aggregator's tool union FILTERED to the tools with an
    // MCP handler (option 2 of
    // `.scratch/archive/mcp-tool-handler-parity/01-non-bbc-tools-have-no-post-handler.md`).
    // Comparing against the filtered union still proves the served schemas are
    // byte-identical to the shared source — the endpoint may drop a tool, but
    // it may never rewrite one.
    let handled = radiobox_orchestrator::http::handled_tool_names();
    // The MCP-only diagnostics (`search_spotify`) follow the union; they come
    // from the same shared module and are never shipped to Gemma.
    let expected_tools: Vec<Value> = default_intent_tools()
        .into_iter()
        .chain(mcp_only_tools())
        .filter(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|name| handled.contains(&name))
        })
        .collect();
    assert_eq!(
        expected_tools.len(),
        handled.len(),
        "filter dropped a handled tool"
    );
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
