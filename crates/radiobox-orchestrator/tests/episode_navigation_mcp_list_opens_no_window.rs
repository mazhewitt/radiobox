//! episode-navigation: "The list request on the MCP surface returns the
//! titles" — the 200 body carries `programme_id` and at most three
//! `{ episode_pid, title }` entries newest unheard first, opens no follow-up
//! window (no `expecting_followup` / `followup_window_ms`) and plays nothing.

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

const PROGRAMME: &str = "b006qshd";

fn episode(pid: &str, title: &str, heard: bool) -> Value {
    contract("programmes-episodes/plain")["episodes"][0]
        .clone()
        .with_field("episode_pid", json!(pid))
        .with_field("title", json!(title))
        .with_field("heard", json!(heard))
        .with_field("resume_from_s", Value::Null)
        .with_field("last_played_at", Value::Null)
}

fn listing(episodes: Vec<Value>) -> Value {
    contract("programmes-episodes/plain").with_field("episodes", Value::Array(episodes))
}

async fn mock_candidates(resolver: &MockServer, source: &str) {
    let candidate = contract("resolve-candidates/basic")["candidates"][0]
        .clone()
        .with_field("source", json!(source));
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("resolve-candidates/basic").with_field("candidates", json!([candidate])),
        ))
        .mount(resolver)
        .await;
}

async fn mock_idle_state(resolver: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(resolver)
        .await;
}

/// Nothing may play on a list request.
async fn refuse_play(resolver: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
        )
        .expect(0)
        .mount(resolver)
        .await;
}

// spec: episode-navigation/the-list-request-on-the-mcp-surface-returns-the-titles
#[tokio::test]
async fn mcp_list_episodes_returns_titles_opens_no_follow_up_window_and_plays_nothing() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver, "tier1").await;
    mock_idle_state(&resolver).await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing(vec![
            episode("m005", "Five", true),
            episode("m004", "Four", false),
            episode("m003", "Three", false),
            episode("m002", "Two", true),
            episode("m001", "One", false),
            episode("m000", "Zero", false),
        ])))
        .mount(&resolver)
        .await;
    refuse_play(&resolver).await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/list_episodes",
        json!({
            "name": "more or less",
            "heard_text": "what other more or less episodes are there",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("list_episodes".to_string()));
    assert_eq!(body["result"]["programme_id"], PROGRAMME);
    assert_eq!(
        body["result"]["episodes"],
        json!([
            { "episode_pid": "m004", "title": "Four" },
            { "episode_pid": "m003", "title": "Three" },
            { "episode_pid": "m001", "title": "One" },
        ]),
        "at most three, newest unheard first: {body}"
    );
    let result = body["result"].as_object().expect("result object");
    let mut keys: Vec<&str> = result.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["episodes", "programme_id"], "no follow-up window: {body}");
    assert!(body.get("expecting_followup").is_none(), "no follow-up window: {body}");
    assert!(body.get("followup_window_ms").is_none(), "no follow-up window: {body}");
    drop(resolver);
}
