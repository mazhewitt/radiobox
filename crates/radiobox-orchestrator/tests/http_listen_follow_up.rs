//! `/listen` end-to-end coverage for the no-wake follow-up EXECUTOR (Group 3).
//!
//! These exercise the `source=follow_up` branch of `post_listen` through the
//! real router with a stubbed Ollama decider (TEST_STRATEGY layer 3). The
//! exhaustive routing/state matrix is the pure-function suite in
//! `crate::follow_up`; these lock the integration wiring the pure tests
//! cannot reach: the live-window gate, the decider call, and the
//! keep-listening (Discard) response shape.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tower::util::ServiceExt;

/// An Ollama stub whose `/api/chat` always returns the given text content —
/// used to pin the follow-up decider's verdict deterministically.
async fn spawn_ollama_returning_text(content: &'static str) -> TestServer {
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || async move {
                Json(json!({
                    "message": { "role": "assistant", "content": content },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
    spawn_server(app).await
}

fn closed_clarification() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::WhichStation,
        candidates: vec![Candidate {
            id: "radio4".to_string(),
            label: "Radio 4".to_string(),
        }],
        original_query: "the archers omnibus".to_string(),
        prompt_spoken: "I didn't find that — which station?".to_string(),
        rounds_used: 0,
    }
}

async fn result_json(response: axum::response::Response) -> Value {
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    serde_json::from_slice(&body).expect("json")
}

/// An `unrelated` reply into an open window is DISCARDED: the window stays
/// open (round not consumed), the duck is held, and the response tells the
/// satellite to keep listening for the remaining window.
#[tokio::test]
async fn follow_up_unrelated_reply_keeps_window_open() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_text("unrelated").await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    // Open a live follow-up window directly on the conversation entity.
    state
        .conversation
        .open_follow_up(
            closed_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;
    assert!(state.conversation.is_awaiting_follow_up().await);

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-fu-1",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let body = result_json(response).await;
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["result"]["follow_up"], json!("discarded"));
    // Keep-listening: the satellite is told to re-arm for the remaining window.
    assert_eq!(body["result"]["expecting_followup"], json!(true));

    // The window stayed OPEN — a discard does not consume the round.
    assert!(
        state.conversation.is_awaiting_follow_up().await,
        "an unrelated reply must NOT close the window"
    );

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// A `source=follow_up` request with NO open window (10.1) is handled as an
/// ordinary utterance — the follow-up branch is skipped entirely (no
/// `follow_up: discarded` marker, no stale-`pending` match).
#[tokio::test]
async fn follow_up_source_with_no_open_window_is_ordinary() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_text("unrelated").await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    assert!(!state.conversation.is_awaiting_follow_up().await);

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-fu-2",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    // Handled by the ordinary pipeline — NOT the follow-up keep-listening path.
    let body = result_json(response).await;
    assert_ne!(
        body["result"]["follow_up"],
        json!("discarded"),
        "with no open window, the follow-up branch must be skipped"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}
