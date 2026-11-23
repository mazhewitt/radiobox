//! Podcasts capability: a bare "play in our time" (no `podcast` marker,
//! no "on spotify") is NOT claimed by the Spotify skill; the turn goes
//! through `play_audio` and the resolver's on-demand path, and the
//! response is the BBC In Our Time (`b006qykl`) tier1 play.
//!
//! The resolver's tier1 catalog short-circuit on `b006qykl` for the
//! query "in our time" is proven on the resolver side by
//! `resolver/tests/unit/mergedSearch.test.ts` ("9.1 short-circuits on a
//! single high-confidence Tier 1 hit"); here the resolver is a
//! contract-shaped stub that records every request it receives.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{StatusCode, Uri};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::spotify::intent::claim_regex_matches;
use serde_json::{json, Value};

const IN_OUR_TIME_PID: &str = "b006qykl";

/// The resolver's answer for `path`, built from the generated contracts
/// and pointed at In Our Time.
fn resolver_body(path: &str) -> Value {
    match path {
        "/play" => contract("play/tier1")
            .with_field("programme_id", json!(IN_OUR_TIME_PID))
            .with_field("title", json!("In Our Time")),
        "/play/chosen" => contract("play-chosen/tier1-by-pid")
            .with_field("programme_id", json!(IN_OUR_TIME_PID))
            .with_field("title", json!("In Our Time")),
        "/resolve/candidates" => {
            let basic = contract("resolve-candidates/basic");
            let only = basic["candidates"][0]
                .clone()
                .with_field("programme_id", json!(IN_OUR_TIME_PID))
                .with_field("title", json!("In Our Time"))
                .with_field("score", json!(1.0));
            basic
                .with_field("query", json!("in our time"))
                .with_field("candidates", json!([only]))
        }
        "/catalog/match" => contract("catalog-match/directory")
            .with_field("pid", json!(IN_OUR_TIME_PID))
            .with_field("title", json!("In Our Time")),
        _ => contract("state/idle"),
    }
}

/// Resolver stub that records (path, body) of every request.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<(String, String)>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let tracked = seen.clone();
    let app = Router::new().fallback(move |uri: Uri, body: Bytes| {
        let tracked = tracked.clone();
        async move {
            let path = uri.path().to_string();
            tracked
                .lock()
                .expect("resolver tracker lock")
                .push((path.clone(), String::from_utf8_lossy(&body).to_string()));
            (StatusCode::OK, Json(resolver_body(&path)))
        }
    });
    (spawn_server(app).await, seen)
}

// spec: podcasts/play-in-our-time-routes-to-this-capability
#[tokio::test]
async fn play_in_our_time_routes_via_play_audio_to_the_bbc_in_our_time_programme() {
    let utterance = "play in our time";
    assert!(
        !claim_regex_matches(utterance),
        "the Spotify claim must not fire on a bare \"{utterance}\""
    );

    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "play_audio",
        json!({ "name": "in our time", "heard_text": "play in our time" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (resolver, resolver_requests) = spawn_recording_resolver().await;

    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    // Resolve calls are gated on dry_run; the turn must reach the resolver.
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    let (status, body) = post_say_text(router(state), utterance).await;

    // Routed via play_audio, not the Spotify skill.
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], Value::String("play_audio".into()), "body: {body}");
    assert!(
        !body.to_string().contains("play_spotify") && !body.to_string().contains("spotify_"),
        "the Spotify skill must not be involved, body: {body}"
    );

    // The resolver's on-demand path was asked for "in our time".
    let seen = resolver_requests.lock().expect("resolver tracker lock").clone();
    let play_paths = ["/catalog/match", "/play", "/resolve/candidates", "/play/chosen"];
    let asked: Vec<&(String, String)> =
        seen.iter().filter(|(p, _)| play_paths.contains(&p.as_str())).collect();
    assert!(!asked.is_empty(), "resolver on-demand path not consulted, saw: {seen:?}");
    assert!(
        asked.iter().any(|(_, b)| b.to_lowercase().contains("in our time")),
        "resolver was not asked for \"in our time\", saw: {seen:?}"
    );

    // This capability owns the response: the BBC In Our Time play.
    assert!(
        body.to_string().contains(IN_OUR_TIME_PID) || body.to_string().contains("In Our Time"),
        "response must carry the In Our Time play, body: {body}"
    );
    assert!(body.get("error").map_or(true, Value::is_null), "body: {body}");
}
