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

const PROGRAMME: &str = "b006qshd";

fn episode(pid: &str, title: &str, last_played_at: Option<&str>) -> Value {
    json!({
        "episode_pid": pid,
        "title": title,
        "published_at": "2026-09-10T09:00:00Z",
        "duration_s": 1680.0,
        "heard": false,
        "resume_from_s": Value::Null,
        "last_played_at": last_played_at,
    })
}

async fn mock_candidates(resolver: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "candidates": [{
                "programme_id": PROGRAMME,
                "title": "More or Less",
                "href": "/sounds/play/b006qshd",
                "source": "tier1",
                "score": 0.9375,
            }],
        })))
        .mount(resolver)
        .await;
}

/// Nothing is loaded in the resolver (the headline case: the user just
/// finished the newest episode and it stopped), so the cursor comes from the
/// listing's `last_played_at` alone.
async fn mock_idle_state(resolver: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
        .mount(resolver)
        .await;
}

async fn mock_listings(resolver: &MockServer, episodes: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param_is_missing("edition_of"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "programme_id": PROGRAMME,
            "episodes": episodes.clone(),
        })))
        .mount(resolver)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param("edition_of", "m002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "programme_id": PROGRAMME,
            "episodes": episodes,
        })))
        .mount(resolver)
        .await;
}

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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "title": "More or Less",
            "source": "tier1",
        })))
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing", "title": "More or Less", "source": "tier1",
        })))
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
