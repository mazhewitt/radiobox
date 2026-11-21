//! MCP contract — `play_audio` with an episode selector (`bbc-episode-stepping`
//! task 3.3, delta spec `mcp-tool-surface`: "play_audio with an episode
//! selector plays that episode").
//!
//! Drives the real HTTP surface against a wiremock resolver: the `episode`
//! argument must reach `on_demand::execute` as a classified selector, the
//! envelope must name the stepped-to episode, and a selector that resolves
//! nothing must be HTTP 404 `unknown_entity` with nothing played (the MCP
//! surface cannot ask).

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

const PROGRAMME: &str = "b006qshd";

/// One listing entry with the resolver's exact field set, taken from the
/// generated contract fixture (`contracts/resolver/**`) and varied only where
/// this test cares — so a resolver wire change is a red test here rather than
/// a hand-typed subset that quietly stops resembling the wire.
fn episode(pid: &str, title: &str, last_played_at: Option<&str>) -> Value {
    let mut entry = contract("programmes-episodes/plain")["episodes"][0].clone();
    entry = entry
        .with_field("episode_pid", json!(pid))
        .with_field("title", json!(title))
        .with_field("heard", json!(false))
        .with_field("resume_from_s", Value::Null)
        .with_field("last_played_at", json!(last_played_at));
    entry
}

/// The listing body over those entries.
fn listing(episodes: Vec<Value>) -> Value {
    contract("programmes-episodes/plain").with_field("episodes", Value::Array(episodes))
}

async fn mock_candidates(resolver: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        // One candidate only: the fixture's second (a lower-scored Tier 3
        // near-match) would put this turn in front of the LLM ranker, which
        // is not what the selector contract is about.
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("resolve-candidates/basic").with_field(
                "candidates",
                json!([contract("resolve-candidates/basic")["candidates"][0]]),
            ),
        ))
        .mount(resolver)
        .await;
}

/// Nothing is loaded in the resolver (the headline case: the user just
/// finished the newest episode and it stopped), so the cursor comes from the
/// listing's `last_played_at` alone.
async fn mock_idle_state(resolver: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(resolver)
        .await;
}

async fn mock_listings(resolver: &MockServer, episodes: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param_is_missing("edition_of"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing(episodes.clone())))
        .mount(resolver)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param("edition_of", "m002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing(episodes)))
        .mount(resolver)
        .await;
}

// spec: episode-navigation/previous-plays-the-older-neighbour-of-the-cursor
// spec: episode-navigation/the-cursor-survives-finishing-the-episode
#[tokio::test]
async fn play_audio_with_an_episode_selector_plays_the_older_neighbour() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_idle_state(&resolver).await;
    mock_listings(
        &resolver,
        vec![
            episode("m002", "Bare minimum", Some("2026-09-11T10:00:00Z")),
            episode("m001", "Is every card shuffle unique?", None),
        ],
    )
    .await;
    // Played BY PID: an exact-body matcher so a selector that silently fell
    // through to "the newest episode" cannot satisfy this test.
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(body_partial_json(json!({ "episode_pid": "m001" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier1-by-pid").with_field("episode_pid", json!("m001")),
        ))
        .expect(1)
        .mount(&resolver)
        .await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({
            "name": "more or less",
            "episode": "previous",
            "heard_text": "play the previous more or less",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("play_audio".to_string()));
    assert_eq!(body["result"]["episode_pid"], "m001");
    assert_eq!(
        body["result"]["spoken_confirmation"],
        // The programme label is the heard name (as every BBC confirmation
        // does); what matters here is that the stepped-to EPISODE is named.
        "Playing more or less, Is every card shuffle unique?"
    );
}

// spec: episode-navigation/a-miss-on-a-surface-that-cannot-ask-is-a-typed-error
#[tokio::test]
async fn play_audio_with_a_selector_that_resolves_nothing_is_a_404_and_plays_nothing() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_idle_state(&resolver).await;
    // The cursor is the OLDEST entry, so "previous" steps off the end of the
    // listing. Never a fall back to the newest episode.
    mock_listings(
        &resolver,
        vec![episode(
            "m002",
            "Bare minimum",
            Some("2026-09-11T10:00:00Z"),
        )],
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
        )
        .expect(0)
        .mount(&resolver)
        .await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({
            "name": "more or less",
            "episode": "previous",
            "heard_text": "play the previous more or less",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(body["tool"], Value::String("play_audio".to_string()));
    assert_eq!(body["error"]["kind"], "unknown_entity");
    assert!(body["result"].is_null());
}

// ---------------------------------------------------------------------------
// Topic phrases on the MCP surface (`bbc-episode-topic-and-list` task 3.6,
// delta spec `mcp-tool-surface` / `episode-navigation` scenario "Ambiguous
// topic on a surface that cannot ask is a typed error").
//
// The topic path takes its own whole-feed listing call (`limit=2000`), so
// these tests stub that shape separately from the stepping helpers above.
// ---------------------------------------------------------------------------

/// A listing entry for the whole-feed (`limit=2000`) topic search: the real
/// wire shape with only the fields the topic scorer reads varied, and
/// subtitle/description nulled so the score comes from the TITLE alone.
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

/// Both listing calls a topic turn makes: the cursor read (no `limit`) and the
/// whole-feed search (`limit=2000`). Nothing has ever been played, so there is
/// no cursor and neither call carries `edition_of`.
async fn mock_topic_listings(resolver: &MockServer, episodes: Vec<Value>) {
    let body =
        contract("programmes-episodes/limit-2000").with_field("episodes", Value::Array(episodes));
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param("limit", "2000"))
        .and(query_param_is_missing("edition_of"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body.clone()))
        .mount(resolver)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param_is_missing("limit"))
        .and(query_param_is_missing("edition_of"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(resolver)
        .await;
}

#[tokio::test]
async fn play_audio_with_a_confident_topic_plays_that_episode() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_idle_state(&resolver).await;
    mock_topic_listings(
        &resolver,
        vec![
            topic_episode("m002", "Bare minimum", "2026-01-01T00:00:00.000Z"),
            topic_episode(
                "m001",
                "Is every card shuffle unique?",
                "2025-12-31T00:00:00.000Z",
            ),
            topic_episode("m000", "Counting the homeless", "2025-12-30T00:00:00.000Z"),
        ],
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(body_partial_json(json!({ "episode_pid": "m001" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier1-by-pid").with_field("episode_pid", json!("m001")),
        ))
        .expect(1)
        .mount(&resolver)
        .await;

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

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["result"]["episode_pid"], "m001");
}

// spec: episode-navigation/ambiguous-topic-on-a-surface-that-cannot-ask-is-a-typed-error
#[tokio::test]
async fn play_audio_with_an_ambiguous_topic_is_a_404_naming_the_candidates() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_idle_state(&resolver).await;
    mock_topic_listings(
        &resolver,
        vec![
            topic_episode("m003", "Brexit and the pound", "2026-01-01T00:00:00.000Z"),
            topic_episode("m002", "Brexit borders", "2025-12-31T00:00:00.000Z"),
            topic_episode("m001", "Brexit again", "2025-12-30T00:00:00.000Z"),
            topic_episode("m000", "Counting the homeless", "2025-12-29T00:00:00.000Z"),
        ],
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
        )
        .expect(0)
        .mount(&resolver)
        .await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({
            "name": "more or less",
            "episode": "brexit",
            "heard_text": "play the more or less about brexit",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(body["error"]["kind"], "unknown_entity");
    let message = body["error"]["message"].as_str().unwrap_or_default();
    for title in ["Brexit and the pound", "Brexit borders", "Brexit again"] {
        assert!(
            message.contains(title),
            "the refusal must name every candidate; missing {title:?} in {message:?}"
        );
    }
    assert!(
        message.contains("brexit"),
        "the refusal must quote the phrase; got {message:?}"
    );
    assert!(body["result"].is_null());
}

#[tokio::test]
async fn play_audio_with_a_topic_that_matches_nothing_is_a_404_and_plays_nothing() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_idle_state(&resolver).await;
    mock_topic_listings(
        &resolver,
        vec![
            topic_episode("m002", "Bare minimum", "2026-01-01T00:00:00.000Z"),
            topic_episode("m001", "Counting the homeless", "2025-12-31T00:00:00.000Z"),
        ],
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
        )
        .expect(0)
        .mount(&resolver)
        .await;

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

    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(body["error"]["kind"], "unknown_entity");
    assert_eq!(
        body["error"]["message"],
        "No episode matched the selector for more or less (no_topic_match)"
    );
}
