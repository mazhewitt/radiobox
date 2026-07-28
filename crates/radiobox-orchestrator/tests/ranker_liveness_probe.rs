//! `/health`'s ranker-liveness block.
//!
//! Two of these tests pin design decisions rather than behaviour, and both
//! exist because `/health` drives Quadlet `HealthOnFailure=kill`:
//!
//! * `health_poll_never_invokes_the_ranker` pins "the probe runs on its own
//!   schedule, `/health` reads a cached result" — inlining the LLM call into
//!   the handler puts a multi-second call on a 10-second liveness budget.
//! * `degraded_ranker_does_not_flip_health_status` pins "a degraded ranker is
//!   informational only" — letting it fail the response turns an Ollama
//!   outage into an orchestrator restart storm.

mod http_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_probe::RankerProbeResult;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

/// An Ollama stub that counts `/api/chat` calls (the ranker's endpoint) and
/// separately serves `/api/tags` (the existing dependency reachability probe,
/// which /health legitimately calls on every poll).
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let counter = chat_calls.clone();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let counter = counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "message": {"role": "assistant", "content": "{\"index\": 1}"},
                        "done": true
                    }))
                }
            }),
        );
    (spawn_server(app).await, chat_calls)
}

async fn get_health(app: Router) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&body).expect("json"))
}

#[tokio::test]
async fn health_poll_never_invokes_the_ranker() {
    let (ollama, chat_calls) = spawn_counting_ollama().await;

    // `ServerState::new` is synchronous and reads OLLAMA_BASE_URL via
    // `VoiceConfig::default()`, so the process-wide env mutation is confined
    // to this non-async block — the guard is never held across an await.
    let state = {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
        let state = ServerState::new(test_config()).expect("server state");
        match previous {
            Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
        state
    };

    for _ in 0..5 {
        let (status, json) = get_health(router(state.clone())).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            json.get("ranker").is_some(),
            "/health must carry a ranker block"
        );
    }

    assert_eq!(
        chat_calls.load(Ordering::SeqCst),
        0,
        "/health must read a CACHED probe result — never call the ranker \
         inline. /health drives Quadlet HealthOnFailure=kill on a 10s budget; \
         a multi-second LLM call there can false-kill a live orchestrator."
    );
}

#[tokio::test]
async fn degraded_ranker_does_not_flip_health_status() {
    let state = ServerState::new(test_config()).expect("server state");
    state
        .ranker_probe
        .record(RankerProbeResult {
            ok: false,
            reason: Some("ranker unreachable: POST /api/chat".to_string()),
            checked_at: "2026-07-27T09:00:00Z".to_string(),
        })
        .await;

    let (status, json) = get_health(router(state)).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "a degraded ranker is NOT an orchestrator liveness failure — the \
         orchestrator degrades to the deterministic fallback and keeps \
         working. Failing /health here turns an Ollama outage into a \
         container restart storm."
    );
    assert_eq!(json["ranker"]["status"], Value::String("degraded".into()));
    assert_eq!(
        json["ranker"]["reason"],
        Value::String("ranker unreachable: POST /api/chat".into())
    );
    assert_eq!(
        json["ranker"]["last_probe_at"],
        Value::String("2026-07-27T09:00:00Z".into())
    );
    // The rest of the response is untouched — the block is additive.
    assert_eq!(json["orchestrator"]["running"], Value::Bool(true));
}

#[tokio::test]
async fn never_run_probe_is_distinguishable_from_a_passed_one() {
    // Never run: status "unknown", null timestamp. "The probe says ok" is
    // meaningless if you can't tell it last ran three days ago — or never.
    let state = ServerState::new(test_config()).expect("server state");
    let (status, json) = get_health(router(state)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ranker"]["status"], Value::String("unknown".into()));
    assert_eq!(json["ranker"]["last_probe_at"], Value::Null);

    // Passed: status "ok", with the timestamp of the probe that passed.
    let state = ServerState::new(test_config()).expect("server state");
    state
        .ranker_probe
        .record(RankerProbeResult {
            ok: true,
            reason: None,
            checked_at: "2026-07-27T09:15:00Z".to_string(),
        })
        .await;
    let (status, json) = get_health(router(state)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ranker"]["status"], Value::String("ok".into()));
    assert_eq!(
        json["ranker"]["last_probe_at"],
        Value::String("2026-07-27T09:15:00Z".into())
    );
    assert!(
        json["ranker"].get("reason").is_none(),
        "a passing probe carries no reason"
    );
}
