//! Spoken response for an on-demand programme request: the confirmation is
//! deferred until the resolver has answered the play successfully. One event
//! log is shared by the resolver stub and the Piper stub, so the order of
//! "play requested", "play answered" and "confirmation spoken" is observable.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

type Events = Arc<Mutex<Vec<String>>>;

fn push(events: &Events, event: &str) {
    events.lock().unwrap().push(event.to_string());
}

/// Two contract candidates far enough apart that the deterministic path
/// clears without consulting the ranker.
fn clear_winner_candidates() -> Value {
    let basic = contract("resolve-candidates/basic");
    let first = basic["candidates"][0].clone().with_field("score", json!(0.98));
    let other = basic["candidates"][1].clone().with_field("score", json!(0.05));
    basic.with_field("candidates", json!([first, other]))
}

/// Resolver stub: every play route records when it is called and, after a
/// short stub latency, when it answers successfully.
async fn spawn_resolver(events: Events) -> TestServer {
    let candidates = clear_winner_candidates();
    let mut app = Router::new()
        .route(
            "/resolve/candidates",
            post(move || {
                let body = candidates.clone();
                async move { Json(body) }
            }),
        )
        .route(
            "/state",
            get(|| async { Json(contract("state/idle")) }),
        );
    for route in ["/play/chosen", "/play", "/resolve/chosen"] {
        let ev = events.clone();
        app = app.route(
            route,
            post(move || {
                let ev = ev.clone();
                async move {
                    push(&ev, "play:requested");
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    push(&ev, "play:answered");
                    (StatusCode::OK, Json(contract("play-chosen/tier1-by-pid")))
                }
            }),
        );
    }
    spawn_server(app).await
}

async fn spawn_piper(events: Events) -> TestServer {
    let app = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let ev = events.clone();
            async move {
                let text = body["text"].as_str().unwrap_or("").to_string();
                push(&ev, &format!("speak:{text}"));
                Json(json!({ "ok": true, "duration_ms": 10 }))
            }
        }),
    );
    spawn_server(app).await
}

// spec: spoken-response/voice-programme-fallback-speaks-only-after-playback-succeeds
#[tokio::test]
async fn on_demand_programme_confirmation_is_spoken_only_after_play_succeeds() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "play_audio",
        json!({ "name": "More or Less", "heard_text": "play more or less" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let events: Events = Arc::default();
    let resolver = spawn_resolver(events.clone()).await;
    let piper = spawn_piper(events.clone()).await;

    let mut cfg = config_with_tts_satellite(&piper.base_url, "http://127.0.0.1:1");
    cfg.resolver_url = resolver.base_url.clone();
    assert!(cfg.tts_enabled);
    let app = router(ServerState::new(cfg).expect("server state"));

    let (status, body) = post_say_text(app, "play more or less").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], json!("play_audio"), "body: {body}");

    let log = events.lock().unwrap().clone();
    let requested = log
        .iter()
        .position(|e| e == "play:requested")
        .unwrap_or_else(|| panic!("resolver play never called; events {log:?}"));
    let answered = log
        .iter()
        .position(|e| e == "play:answered")
        .unwrap_or_else(|| panic!("resolver play never answered; events {log:?}"));
    let speaks: Vec<usize> = log
        .iter()
        .enumerate()
        .filter(|(_, e)| e.starts_with("speak:"))
        .map(|(i, _)| i)
        .collect();
    assert!(!speaks.is_empty(), "confirmation never spoken; events {log:?}");
    for i in &speaks {
        assert!(*i > requested, "spoke before /play was called; events {log:?}");
        assert!(*i > answered, "spoke before the play result was known; events {log:?}");
    }
}
