//! 06-C: `/health`'s Ollama probe targets `Config.subsystems.ollama_base_url`
//! (read once from `OLLAMA_BASE_URL` at startup), not a fresh env read.
//! Own binary: it sets process env to a DIFFERENT, dead URL to prove the
//! probe no longer consults it.

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use http_common::{spawn_server, test_config};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

#[tokio::test]
async fn health_probes_the_configured_ollama_url_not_the_live_env() {
    let ollama = spawn_server(
        Router::new().route("/api/tags", get(|| async { Json(json!({ "models": [] })) })),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let mut cfg = test_config();
    cfg.subsystems.ollama_base_url = ollama.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    let response = router(state)
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body"),
    )
    .expect("json");
    assert_eq!(
        body["ollama"]["base_url"],
        Value::String(ollama.base_url.clone())
    );
    assert_eq!(body["ollama"]["reachable"], Value::Bool(true), "{body}");
}
