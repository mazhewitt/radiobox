//! Podcasts capability boundary: "play the in our time podcast" and
//! "play in our time on spotify" are Spotify requests. The word
//! `podcast` / `spotify` claims the utterance for the Spotify skill
//! before any BBC tool is considered, so no `play_audio` dispatch is
//! made and the resolver (which hosts the tier1 podcast catalog) is
//! never asked anything.
//!
//! Offline: Ollama is a stub that would answer `play_audio` if it were
//! ever asked for a BBC intent, and the resolver is a stub that records
//! every request it receives.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::{StatusCode, Uri};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

/// Resolver stub that records the path of every request it receives.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let tracked = seen.clone();
    let app = Router::new().fallback(move |uri: Uri| {
        let tracked = tracked.clone();
        async move {
            tracked.lock().expect("resolver tracker lock").push(uri.path().to_string());
            (StatusCode::OK, Json(json!({})))
        }
    });
    (spawn_server(app).await, seen)
}

async fn assert_routes_to_spotify_without_bbc(utterance: &str) {
    let _guard = env_guard();
    // If the BBC path were ever taken, the LLM would pick play_audio.
    let ollama = spawn_ollama_returning_tool(
        "play_audio",
        json!({ "query": "in our time", "heard_text": utterance }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let (resolver, resolver_requests) = spawn_recording_resolver().await;

    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    let (_status, body) = post_say_text(router(state), utterance).await;

    // No Spotify credentials offline, so the Spotify skill itself
    // answers `spotify_unauthorised`: the turn ended in that skill.
    assert_eq!(body["error"]["kind"], Value::String("spotify_unauthorised".into()), "body: {body}");
    assert_eq!(body["tool"], Value::String("play_spotify".into()), "body: {body}");
    assert_ne!(body["tool"], Value::String("play_audio".into()), "body: {body}");
    assert!(
        !body.to_string().contains("play_audio"),
        "no play_audio dispatch expected, body: {body}"
    );
    let seen = resolver_requests.lock().expect("resolver tracker lock").clone();
    assert!(
        seen.is_empty(),
        "resolver (tier1 catalog) must not be consulted, saw: {seen:?}"
    );
}

// spec: podcasts/play-the-in-our-time-podcast-does-not-route-to-this-capability
#[tokio::test]
async fn play_the_in_our_time_podcast_routes_to_spotify_not_the_bbc_catalog() {
    assert_routes_to_spotify_without_bbc("play the in our time podcast").await;
}

// spec: podcasts/play-the-in-our-time-podcast-does-not-route-to-this-capability
#[tokio::test]
async fn play_in_our_time_on_spotify_routes_to_spotify_not_the_bbc_catalog() {
    assert_routes_to_spotify_without_bbc("play in our time on spotify").await;
}
