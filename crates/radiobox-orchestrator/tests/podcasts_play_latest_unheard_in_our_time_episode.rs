//! Podcasts capability, orchestrator half of "play latest episode of a
//! curated podcast via Tier 1 RSS short-circuit": "play in our time" routes
//! to `play_audio` and the resolver's on-demand path, the Tier 1 pick for
//! `b006qykl` goes through heard-aware selection, and because the newest
//! episode in the listing is UNHEARD it plays that newest episode (no offer,
//! no resume seek).
//!
//! The resolver half (catalog short-circuit, Tier 3 not waited on, newest
//! RSS enclosure played) is proven by
//! `resolver/tests/unit/podcastsPlayLatestCuratedViaTier1RssShortCircuit.test.ts`.
//! Here the resolver is a contract-shaped stub that records every request.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{StatusCode, Uri};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const IN_OUR_TIME_PID: &str = "b006qykl";
const NEWEST_EPISODE_PID: &str = "m002new1";

/// The episode listing for In Our Time: the newest episode is unheard and
/// never played; an older one below it is part-heard (so a selection that
/// preferred resuming, or offered something else, would show).
fn in_our_time_listing() -> Value {
    let plain = contract("programmes-episodes/plain");
    let mut episodes = plain["episodes"].as_array().expect("episodes array").clone();
    episodes[0] = episodes[0]
        .clone()
        .with_field("episode_pid", json!(NEWEST_EPISODE_PID))
        .with_field("title", json!("Newest"))
        .with_field("heard", json!(false))
        .with_field("resume_from_s", Value::Null)
        .with_field("last_played_at", Value::Null);
    assert_eq!(episodes[2]["resume_from_s"], json!(840), "an older part-heard episode");
    plain
        .with_field("programme_id", json!(IN_OUR_TIME_PID))
        .with_field("episodes", Value::Array(episodes))
}

/// The resolver's answer for `path`, built from the generated contracts and
/// pointed at In Our Time.
fn resolver_body(path: &str) -> Value {
    match path {
        "/play" => contract("play/tier1")
            .with_field("programme_id", json!(IN_OUR_TIME_PID))
            .with_field("title", json!("In Our Time")),
        "/play/chosen" => contract("play-chosen/tier1-by-pid")
            .with_field("programme_id", json!(IN_OUR_TIME_PID))
            .with_field("episode_pid", json!(NEWEST_EPISODE_PID))
            .with_field("title", json!("In Our Time — Newest")),
        "/resolve/candidates" => {
            let basic = contract("resolve-candidates/basic");
            let only = basic["candidates"][0]
                .clone()
                .with_field("programme_id", json!(IN_OUR_TIME_PID))
                .with_field("title", json!("In Our Time"))
                .with_field("source", json!("tier1"))
                .with_field("score", json!(1.0));
            basic
                .with_field("query", json!("in our time"))
                .with_field("candidates", json!([only]))
        }
        "/catalog/match" => contract("catalog-match/directory")
            .with_field("pid", json!(IN_OUR_TIME_PID))
            .with_field("title", json!("In Our Time")),
        p if p == format!("/programmes/{IN_OUR_TIME_PID}/episodes") => in_our_time_listing(),
        _ => contract("state/idle"),
    }
}

/// Resolver stub that records (path, query, body) of every request.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<(String, String, String)>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let tracked = seen.clone();
    let app = Router::new().fallback(move |uri: Uri, body: Bytes| {
        let tracked = tracked.clone();
        async move {
            let path = uri.path().to_string();
            tracked.lock().expect("resolver tracker lock").push((
                path.clone(),
                uri.query().unwrap_or_default().to_string(),
                String::from_utf8_lossy(&body).to_string(),
            ));
            (StatusCode::OK, Json(resolver_body(&path)))
        }
    });
    (spawn_server(app).await, seen)
}

// spec: podcasts/play-latest-episode-of-a-curated-podcast-via-tier-1-rss-short-circuit
#[tokio::test]
async fn play_in_our_time_plays_the_newest_unheard_tier1_episode() {
    let utterance = "play in our time";
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "play_audio",
        json!({ "name": "in our time", "heard_text": utterance }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (resolver, resolver_requests) = spawn_recording_resolver().await;

    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    // Resolve and listing calls are gated on dry_run; the turn must reach them.
    cfg.dry_run = false;
    // Heard-aware selection lives on the ranked on-demand path, which is on
    // by default in production.
    cfg.subsystems.on_demand_ranking = true;
    let state = ServerState::new(cfg).expect("server state");
    let (status, body) = post_say_text(router(state), utterance).await;
    let seen = resolver_requests.lock().expect("resolver tracker lock").clone();

    // Routed via play_audio and the resolver's on-demand path for "in our time".
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], json!("play_audio"), "body: {body}");
    assert!(
        seen.iter().any(|(p, q, b)| {
            p == "/resolve/candidates"
                && (b.to_lowercase().contains("in our time")
                    || q.to_lowercase().replace('+', " ").contains("in our time"))
        }),
        "resolver on-demand path not asked for \"in our time\", saw: {seen:?}"
    );

    // Heard-aware selection consulted the b006qykl listing (once: the newest is
    // unheard, so no edition re-fetch for an offer).
    let listings: Vec<_> = seen
        .iter()
        .filter(|(p, _, _)| p == &format!("/programmes/{IN_OUR_TIME_PID}/episodes"))
        .collect();
    assert_eq!(listings.len(), 1, "one listing call expected, saw: {seen:?}");
    assert!(listings[0].1.is_empty(), "no edition_of re-fetch, saw: {seen:?}");

    // It played the newest episode of In Our Time.
    let chosen: Vec<Value> = seen
        .iter()
        .filter(|(p, _, _)| p == "/play/chosen")
        .map(|(_, _, b)| serde_json::from_str(b).expect("play/chosen body is JSON"))
        .collect();
    // An offer ("shall I play ...?") opens a window and never reaches
    // /play/chosen, so exactly one play request means this turn played.
    assert_eq!(chosen.len(), 1, "exactly one play, saw: {seen:?}");
    assert_eq!(chosen[0]["episode_pid"], json!(NEWEST_EPISODE_PID), "play/chosen: {}", chosen[0]);
    assert_eq!(
        chosen[0]["programme_id"],
        json!(IN_OUR_TIME_PID),
        "play/chosen: {}",
        chosen[0]
    );

    // Unheard: from the start (no resume seek), and a play, not a question.
    assert!(
        !seen.iter().any(|(p, _, _)| p == "/seek"),
        "an unheard newest episode is not resumed, saw: {seen:?}"
    );
    assert!(body.get("error").map_or(true, Value::is_null), "body: {body}");
    assert_eq!(body["result"]["state"], json!("playing"), "body: {body}");
    // A plain newest-episode play: no announcement (that is the heard-latest
    // branch, "You've already listened to the latest episode ...").
    assert!(
        body["result"].get("spoken_confirmation").map_or(true, Value::is_null),
        "an unheard newest episode plays without an announcement, body: {body}"
    );
}
