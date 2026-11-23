//! MCP tool surface: a malformed `play_live_radio` request returns HTTP 400
//! with the full typed error envelope (ok, tool, result, error.kind/message).

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use mcp_contract_common::{
    json_post, lock_env, spawn_ollama_stub, spawn_orchestrator, spawn_resolver_stub, EnvGuard,
};

fn assert_validation_envelope(case: &str, status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: status");
    assert_eq!(body["ok"], Value::Bool(false), "{case}: ok in {body}");
    assert_eq!(body["tool"], json!("play_live_radio"), "{case}: tool in {body}");
    assert!(
        body.get("result").is_some_and(Value::is_null),
        "{case}: result must be present and null in {body}"
    );
    assert_eq!(body["error"]["kind"], json!("validation"), "{case}: kind in {body}");
    let message = body["error"]["message"].as_str().unwrap_or_default();
    assert!(!message.is_empty(), "{case}: error.message must be non-empty in {body}");
}

// spec: mcp-tool-surface/validation-failure-returns-http-400-with-a-typed-error
#[tokio::test]
async fn play_live_radio_validation_failure_returns_400_with_typed_envelope() {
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
    assert_validation_envelope("empty body", status, &body);

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "Radio 4" }),
    )
    .await;
    assert_validation_envelope("missing heard_text", status, &body);

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": 42, "heard_text": "play radio 4" }),
    )
    .await;
    assert_validation_envelope("wrong type", status, &body);
}
