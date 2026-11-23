//! Episode navigation — topic phrases end to end through `play_audio`:
//! a confident match plays that entry by pid and names it, and the topic
//! search covers the whole feed (`limit=2000`), not the short cursor listing.
//!
//! Drives the real HTTP surface against a wiremock resolver.

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

const PROGRAMME: &str = "b006qshd";

/// A whole-feed listing entry: the real wire shape, varied only where the
/// topic scorer reads, with subtitle/description nulled so the title decides.
fn topic_episode(pid: &str, title: &str, published_at: &str) -> Value {
    contract("programmes-episodes/limit-2000")["episodes"][0]
        .clone()
        .with_field("episode_pid", json!(pid))
        .with_field("title", json!(title))
        .with_field("subtitle", Value::Null)
        .with_field("description", Value::Null)
        .with_field("published_at", json!(published_at))
        .with_field("heard", json!(false))
        .with_field("resume_from_s", Value::Null)
        .with_field("last_played_at", Value::Null)
}

fn listing_body(episodes: Vec<Value>) -> Value {
    contract("programmes-episodes/limit-2000").with_field("episodes", Value::Array(episodes))
}

async fn mock_candidates(resolver: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("resolve-candidates/basic").with_field(
                "candidates",
                json!([contract("resolve-candidates/basic")["candidates"][0]]),
            ),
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

/// The whole-feed search (`limit=2000`) answers with `whole_feed`; the plain
/// cursor listing (no `limit`) answers with `short_listing`.
async fn mock_listings(resolver: &MockServer, whole_feed: Vec<Value>, short_listing: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param("limit", "2000"))
        .and(query_param_is_missing("edition_of"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing_body(whole_feed)))
        .mount(resolver)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param_is_missing("limit"))
        .and(query_param_is_missing("edition_of"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing_body(short_listing)))
        .mount(resolver)
        .await;
}

async fn mock_play_by_pid(resolver: &MockServer, pid: &str) {
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(body_partial_json(json!({ "episode_pid": pid })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier1-by-pid").with_field("episode_pid", json!(pid)),
        ))
        .expect(1)
        .mount(resolver)
        .await;
}

// spec: episode-navigation/a-confident-topic-match-auto-plays-and-is-named
#[tokio::test]
async fn a_confident_card_shuffle_topic_plays_that_pid_and_names_its_title() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_idle_state(&resolver).await;
    let feed = vec![
        topic_episode("m002", "Bare minimum", "2026-01-01T00:00:00.000Z"),
        topic_episode("m001", "Is every card shuffle unique?", "2025-12-31T00:00:00.000Z"),
        topic_episode("m000", "Counting the homeless", "2025-12-30T00:00:00.000Z"),
    ];
    mock_listings(&resolver, feed.clone(), feed).await;
    mock_play_by_pid(&resolver, "m001").await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({
            "name": "more or less",
            "episode": "about card shuffles",
            "heard_text": "play the more or less about card shuffles",
        }),
    )
    .await;

    // A play, not a question: 200 with the played pid and a confirmation
    // that is exactly "Playing <programme>, <title>" (no question appended).
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["result"]["episode_pid"], "m001");
    assert_eq!(
        body["result"]["spoken_confirmation"],
        "Playing more or less, Is every card shuffle unique?"
    );
    // The by-pid play mock's `expect(1)` is checked when `resolver` drops.
}

// spec: episode-navigation/a-topic-search-spans-the-whole-feed
#[tokio::test]
async fn a_topic_match_that_is_the_300th_newest_entry_is_found_and_plays() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_idle_state(&resolver).await;
    // 300 entries, newest first; only the 300th (oldest) is about Brexit.
    let mut feed: Vec<Value> = (0..299)
        .map(|i| {
            topic_episode(
                &format!("m1{i:05}"),
                &format!("Counting puffins number {i}"),
                "2026-01-01T00:00:00.000Z",
            )
        })
        .collect();
    feed.push(topic_episode(
        "m0brexit",
        "Brexit ten years on",
        "2016-06-24T00:00:00.000Z",
    ));
    assert_eq!(feed.len(), 300);
    // The short cursor listing stops long before the match.
    let short: Vec<Value> = feed[..20].to_vec();
    mock_listings(&resolver, feed, short).await;
    mock_play_by_pid(&resolver, "m0brexit").await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({
            "name": "more or less",
            "episode": "about brexit ten years",
            "heard_text": "play the more or less about brexit ten years",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["result"]["episode_pid"], "m0brexit");
}
