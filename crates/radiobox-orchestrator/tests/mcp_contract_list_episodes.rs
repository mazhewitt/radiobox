//! MCP contract — `POST /mcp/tools/list_episodes`
//! (`bbc-episode-topic-and-list` task 4.4, delta spec `episode-navigation`:
//! "The list request on the MCP surface returns the titles").
//!
//! The surface cannot ask and never plays: it answers with at most three
//! `{ episode_pid, title }` entries, newest unheard first, and refuses a
//! programme it cannot list with HTTP 404 `unknown_entity`.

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

#[tokio::test]
async fn list_episodes_returns_at_most_three_unheard_titles_and_plays_nothing() {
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
    drop(resolver);
}

#[tokio::test]
async fn list_episodes_on_a_tier3_programme_is_a_404_unknown_entity() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver, "tier3").await;
    mock_idle_state(&resolver).await;
    // A healthy listing: the refusal must come from the TIER.
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(listing(vec![episode("m004", "Four", false)])),
        )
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

    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(body["error"]["kind"], "unknown_entity");
    drop(resolver);
}

/// Everything recent heard: HTTP 200 with an empty list, not a 404 — the
/// programme WAS listed, it simply has nothing unheard.
#[tokio::test]
async fn everything_heard_is_an_empty_list_not_an_error() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver, "tier1").await;
    mock_idle_state(&resolver).await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(listing(vec![episode("m005", "Five", true)])),
        )
        .mount(&resolver)
        .await;
    refuse_play(&resolver).await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/list_episodes",
        json!({
            "name": "more or less",
            "heard_text": "what more or less episodes haven't I heard",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["result"]["episodes"], json!([]));
    drop(resolver);
}

/// A dead resolver is a 503 `resolver_unreachable` whose envelope never
/// carries the resolver URL — reqwest's transport-error text names it.
// spec: content-resolution-service/resolve-does-not-appear-in-the-orchestrator-s-mcp-envelope
#[tokio::test]
async fn list_episodes_with_resolver_down_503_message_names_no_resolve_path() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    // Port 1 refuses connections (wiremock pools dropped servers, so a
    // dropped MockServer may still answer).
    let dead_uri = "http://127.0.0.1:1".to_string();

    let orchestrator = spawn_orchestrator_with_dry_run(dead_uri, false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/list_episodes",
        json!({
            "name": "more or less",
            "heard_text": "what other more or less episodes are there",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
    assert_eq!(body["error"]["kind"], "resolver_unreachable");
    let text = body.to_string();
    assert!(!text.contains("/resolve"), "envelope references /resolve: {text}");
    assert!(!text.contains("http://"), "envelope carries a URL: {text}");
}
