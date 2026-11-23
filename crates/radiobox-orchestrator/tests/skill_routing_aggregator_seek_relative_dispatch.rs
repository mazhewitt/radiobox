//! skill-routing: a seek with an amount that only the LLM aggregator can
//! read ("rewind a bit" → the model picks the seconds) is carried out.
//!
//! Companion to `skill_routing_aggregator_seek_relative.rs` (the zero-seek
//! refusal). The regex does not claim "rewind a bit"; the aggregator answers
//! `playback_control { action: "seek_relative", delta_s: -300 }` and the
//! orchestrator must seek the resolver by that amount.

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use mcp_contract_common::{
    json_post, lock_env, spawn_ollama_tool_stub, spawn_orchestrator_with_dry_run,
    spawn_resolver_stub, EnvGuard,
};

#[tokio::test]
async fn an_aggregator_seek_with_an_amount_seeks_the_resolver_by_that_amount() {
    let _guard = lock_env();
    let resolver = spawn_resolver_stub(true).await;
    let ollama = spawn_ollama_tool_stub(
        "playback_control",
        json!({ "action": "seek_relative", "delta_s": -300, "heard_text": "rewind a bit" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_RSS_BASE_URL", "http://127.0.0.1:9");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    // dry_run=false so the orchestrator really calls the resolver stub.
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.base_url.clone(), false).await;

    let (status, body) =
        json_post(&orchestrator.base_url, "/say", json!({ "text": "rewind a bit" })).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert_eq!(body["result"]["action"], json!("seek_relative"), "{body}");
    assert_eq!(body["result"]["delta_s"], json!(-300), "{body}");
    // The stub answers the relative seek; playback_ops maps it to `seeked`.
    assert_eq!(body["result"]["status"], json!("seeked"), "{body}");
    assert_eq!(body["error"], Value::Null, "{body}");
}
