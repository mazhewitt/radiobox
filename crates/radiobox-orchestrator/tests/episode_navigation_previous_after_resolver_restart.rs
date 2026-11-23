//! episode-navigation: "play the previous More or Less" after the resolver
//! has restarted.
//!
//! After a restart nothing is loaded in the resolver (`/state` is idle), so
//! the only trace of "the episode that last played" is the listing's
//! `last_played_at`, which the resolver reads back from its persisted memory
//! file (proven on the resolver side in
//! `resolver/tests/unit/episodeNavigation_briefListenAndRestartCursor.test.ts`).
//! This test feeds that same listing shape (the newest episode played first,
//! an older Radio 4 episode played later) through the real HTTP surface and
//! asserts the step is taken from the older, last-played episode, not from
//! the newest.

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

const PROGRAMME: &str = "b006qshd";

/// The listing as the resolver serves it after the restart: the contract's
/// entries with `last_played_at` set only where the persisted memory has a
/// record. The newest Radio 4 episode played on 10 September, the older
/// Radio 4 episode `m000zz03` on 11 September, so `m000zz03` is the episode
/// that last played.
fn listing_after_restart() -> Value {
    let plain = contract("programmes-episodes/plain");
    let episodes: Vec<Value> = plain["episodes"]
        .as_array()
        .expect("contract listing has episodes")
        .iter()
        .take(8)
        .map(|entry| {
            let pid = entry["episode_pid"].as_str().expect("episode_pid");
            let last_played_at = match pid {
                "m000zz00" => json!("2026-09-10T08:00:00.000Z"),
                "m000zz03" => json!("2026-09-11T09:30:00.000Z"),
                _ => Value::Null,
            };
            entry
                .clone()
                .with_field("heard", json!(false))
                .with_field("resume_from_s", Value::Null)
                .with_field("last_played_at", last_played_at)
        })
        .collect();
    plain.with_field("episodes", Value::Array(episodes))
}

/// The Radio 4 edition of that listing (what `edition_of=m000zz03` returns).
fn radio4_edition_after_restart() -> Value {
    let full = listing_after_restart();
    let radio4: Vec<Value> = full["episodes"]
        .as_array()
        .expect("episodes")
        .iter()
        .filter(|e| e["episode_pid"].as_str().is_some_and(|p| p.starts_with("m0")))
        .cloned()
        .collect();
    full.with_field("episodes", Value::Array(radio4))
}

// spec: episode-navigation/the-cursor-survives-a-resolver-restart
#[tokio::test]
async fn previous_after_a_resolver_restart_steps_from_the_episode_that_last_played() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    // One candidate only, so the turn does not reach the LLM ranker.
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("resolve-candidates/basic").with_field(
                "candidates",
                json!([contract("resolve-candidates/basic")["candidates"][0]]),
            ),
        ))
        .mount(&resolver)
        .await;
    // Restarted resolver: nothing loaded, no live cursor.
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param_is_missing("edition_of"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing_after_restart()))
        .mount(&resolver)
        .await;
    // Only the last-played episode's edition is served: a step anchored on
    // the newest episode (m000zz00) would ask for edition_of=m000zz00 and
    // get nothing.
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .and(query_param("edition_of", "m000zz03"))
        .respond_with(ResponseTemplate::new(200).set_body_json(radio4_edition_after_restart()))
        .expect(1)
        .mount(&resolver)
        .await;
    // The Radio 4 episode before m000zz03 is m000zz04.
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(body_partial_json(json!({ "episode_pid": "m000zz04" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier1-by-pid").with_field("episode_pid", json!("m000zz04")),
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
    assert_eq!(body["result"]["episode_pid"], "m000zz04", "body: {body}");
}
