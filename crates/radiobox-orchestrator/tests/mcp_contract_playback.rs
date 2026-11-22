//! MCP contract — playback_control envelopes (skip, restart, volume) for BBC.

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use mcp_contract_common::{
    json_post, lock_env, spawn_orchestrator, spawn_orchestrator_with_dry_run, spawn_resolver_stub,
    EnvGuard,
};

/// Volume up and down via MCP POST now route to the provider-aware volume
/// dispatch (task 8.3). Default provider is BBC; with dry_run=true the
/// resolver's host_volume dry-run path returns a synthetic result.
#[tokio::test]
async fn mcp_playback_control_volume_returns_bbc_response() {
    let _guard = lock_env();

    // dry_run=true: host_volume dry-run path returns volume_percent and clamped.
    // No resolver process needed.
    let orchestrator = spawn_orchestrator("http://127.0.0.1:9".to_string()).await;

    for (action, heard) in [("volume_up", "louder"), ("volume_down", "quieter")] {
        let (status, body) = json_post(
            &orchestrator.base_url,
            "/mcp/tools/playback_control",
            json!({ "action": action, "heard_text": heard }),
        )
        .await;

        assert_eq!(
            status,
            StatusCode::OK,
            "action '{action}' must return 200: {body}"
        );
        assert_eq!(
            body["ok"],
            Value::Bool(true),
            "action '{action}' must have ok:true: {body}"
        );
        assert_eq!(
            body["tool"],
            Value::String("playback_control".to_string()),
            "action '{action}' wrong tool: {body}"
        );
        assert_eq!(
            body["result"]["action"],
            Value::String(action.to_string()),
            "action '{action}' result.action mismatch: {body}"
        );
        assert_eq!(
            body["result"]["provider"],
            Value::String("bbc".to_string()),
            "action '{action}' result.provider must be 'bbc': {body}"
        );
        assert!(
            body["result"]["volume_percent"].is_number(),
            "action '{action}' result.volume_percent must be a number: {body}"
        );
        assert!(
            body["result"]["clamped"].is_boolean(),
            "action '{action}' result.clamped must be a bool: {body}"
        );
        assert_eq!(
            body["error"],
            Value::Null,
            "action '{action}' error field must be null: {body}"
        );
    }
}

/// Next and Previous are now wired: when the current provider is BBC (the
/// default), they return a graceful refusal envelope with ok:true and
/// `result.status = "not_supported_for_provider"`. HTTP 200, no 502.
// spec: mcp-tool-surface/playback-control-accepts-the-next-action
#[tokio::test]
async fn mcp_playback_control_skip_returns_bbc_refusal() {
    let _guard = lock_env();

    // dry_run=true: no resolver call needed — BBC skip refusal is in-process
    let orchestrator = spawn_orchestrator("http://127.0.0.1:9".to_string()).await;

    for action in ["next", "previous"] {
        let (status, body) = json_post(
            &orchestrator.base_url,
            "/mcp/tools/playback_control",
            json!({ "action": action, "heard_text": action }),
        )
        .await;

        assert_eq!(
            status,
            StatusCode::OK,
            "action '{action}' must return 200: {body}"
        );
        assert_eq!(
            body["ok"],
            Value::Bool(true),
            "action '{action}' must have ok:true: {body}"
        );
        assert_eq!(
            body["tool"],
            Value::String("playback_control".to_string()),
            "action '{action}' wrong tool: {body}"
        );
        assert_eq!(
            body["result"]["action"],
            Value::String(action.to_string()),
            "action '{action}' result.action mismatch: {body}"
        );
        assert_eq!(
            body["result"]["status"],
            Value::String("not_supported_for_provider".to_string()),
            "action '{action}' result.status must be 'not_supported_for_provider': {body}"
        );
        assert_eq!(
            body["result"]["provider"],
            Value::String("bbc".to_string()),
            "action '{action}' result.provider must be 'bbc': {body}"
        );
        assert_eq!(
            body["error"],
            Value::Null,
            "action '{action}' error field must be null: {body}"
        );
    }
}

/// Should-address 2(a): MCP restart path for BBC on-demand content.
// spec: mcp-tool-surface/playback-control-accepts-the-restart-action
#[tokio::test]
async fn mcp_playback_control_restart_bbc_on_demand_returns_ok() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_RSS_BASE_URL", "http://127.0.0.1:9");

    // dry_run=false so the orchestrator actually calls the resolver stub.
    let orchestrator = spawn_orchestrator_with_dry_run(vm.base_url.clone(), false).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "restart", "heard_text": "restart" }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "BBC on-demand restart must return 200: {body}"
    );
    assert_eq!(body["ok"], Value::Bool(true), "ok must be true: {body}");
    assert_eq!(
        body["tool"],
        Value::String("playback_control".to_string()),
        "wrong tool: {body}"
    );
    assert_eq!(
        body["result"]["action"],
        Value::String("restart".to_string()),
        "result.action must be restart: {body}"
    );
    assert_eq!(
        body["result"]["provider"],
        Value::String("bbc".to_string()),
        "result.provider must be bbc: {body}"
    );
    assert_eq!(
        body["result"]["kind"],
        Value::String("on_demand".to_string()),
        "result.kind must be on_demand: {body}"
    );
    assert_eq!(body["error"], Value::Null, "error must be null: {body}");
}

/// Should-address 2(b): MCP volume_up path for BBC content.
// spec: mcp-tool-surface/playback-control-accepts-the-volume-up-action
#[tokio::test]
async fn mcp_playback_control_volume_up_bbc_returns_resolver_volume() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;

    // dry_run=false so the orchestrator actually calls the resolver stub's /volume/host.
    let orchestrator = spawn_orchestrator_with_dry_run(vm.base_url.clone(), false).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "volume_up", "heard_text": "louder" }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "BBC volume_up must return 200: {body}"
    );
    assert_eq!(body["ok"], Value::Bool(true), "ok must be true: {body}");
    assert_eq!(
        body["result"]["action"],
        Value::String("volume_up".to_string()),
        "result.action must be volume_up: {body}"
    );
    assert_eq!(
        body["result"]["provider"],
        Value::String("bbc".to_string()),
        "result.provider must be bbc: {body}"
    );
    assert_eq!(
        body["result"]["volume_percent"],
        Value::Number(60.into()),
        "result.volume_percent must be 60 (from stub): {body}"
    );
    assert_eq!(
        body["result"]["clamped"],
        Value::Bool(false),
        "result.clamped must be false: {body}"
    );
    assert_eq!(body["error"], Value::Null, "error must be null: {body}");
}

/// add-time-based-seek task 9.2: MCP playback_control with action=seek_relative
/// + delta_s=-300 returns an ok envelope routed through playback_ops::seek_relative.
#[tokio::test]
async fn mcp_playback_control_seek_relative_returns_ok() {
    let _guard = lock_env();

    let vm = spawn_resolver_stub(true).await;
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_RSS_BASE_URL", "http://127.0.0.1:9");

    // dry_run=false so the orchestrator actually calls the resolver stub.
    let orchestrator = spawn_orchestrator_with_dry_run(vm.base_url.clone(), false).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({
            "action": "seek_relative",
            "delta_s": -300,
            "heard_text": "rewind 5 minutes",
        }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "seek_relative must return 200: {body}"
    );
    assert_eq!(body["ok"], Value::Bool(true), "ok must be true: {body}");
    assert_eq!(
        body["tool"],
        Value::String("playback_control".to_string()),
        "wrong tool: {body}"
    );
    assert_eq!(
        body["result"]["action"],
        Value::String("seek_relative".to_string()),
        "result.action must be seek_relative: {body}"
    );
    assert_eq!(
        body["result"]["delta_s"],
        Value::Number((-300).into()),
        "result.delta_s must echo the request: {body}"
    );
    // The stub returns position_s=600 + clamped=null for relative_on_demand; the
    // BBC on-demand branch in playback_ops maps that to a `seeked` outcome.
    assert_eq!(
        body["result"]["status"],
        Value::String("seeked".to_string()),
        "result.status must be seeked: {body}"
    );
    assert_eq!(body["error"], Value::Null, "error must be null: {body}");
}

/// task 9.2 — `delta_s` is omitted: orchestrator returns a `missing_amount`
/// status without hitting the resolver.
#[tokio::test]
async fn mcp_playback_control_seek_relative_missing_delta_returns_refusal() {
    let _guard = lock_env();
    let orchestrator = spawn_orchestrator("http://127.0.0.1:9".to_string()).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "seek_relative", "heard_text": "rewind" }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "missing delta_s is a refusal, not a 4xx: {body}"
    );
    assert_eq!(
        body["result"]["status"],
        Value::String("missing_amount".to_string())
    );
}
