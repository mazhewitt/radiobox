//! vm-service-health: the orchestrator never calls the resolver's `/health`
//! before delegating a content request; the resolver gates readiness itself,
//! and the orchestrator's own `/health` probe of the resolver feeds only its
//! health block. Driven end to end through `POST /mcp/tools/play_live_radio` and
//! `GET /health` against a resolver stub that counts every call.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Router;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

struct TestServer {
    base_url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn spawn_server(router: Router) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr = listener.local_addr().expect("listener addr");
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve router");
    });
    TestServer {
        base_url: format!("http://{}", addr),
        task,
    }
}

#[derive(Clone, Default)]
struct Calls {
    health: Arc<AtomicUsize>,
    play: Arc<AtomicUsize>,
}

/// Resolver stub: `/play` answers `play_status` + `play_body`, `/health`
/// answers `health_status`; both count their calls.
async fn spawn_counting_resolver(
    play_status: u16,
    play_body: Value,
    health_status: u16,
) -> (TestServer, Calls) {
    let calls = Calls::default();
    let play_status = StatusCode::from_u16(play_status).expect("play status");
    let health_status = StatusCode::from_u16(health_status).expect("health status");
    let play_calls = calls.play.clone();
    let health_calls = calls.health.clone();
    let play_body = play_body.to_string();
    let router = Router::new()
        .route(
            "/play",
            post(move || {
                let body = play_body.clone();
                let play_calls = play_calls.clone();
                async move {
                    play_calls.fetch_add(1, Ordering::SeqCst);
                    (
                        play_status,
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        body,
                    )
                }
            }),
        )
        .route(
            "/health",
            get(move || {
                let health_calls = health_calls.clone();
                async move {
                    health_calls.fetch_add(1, Ordering::SeqCst);
                    (
                        health_status,
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        json!({ "vpn": { "connected": false }, "browser": { "running": false } })
                            .to_string(),
                    )
                }
            }),
        );
    (spawn_server(router).await, calls)
}

async fn spawn_orchestrator(resolver_url: String) -> TestServer {
    let cfg = Config {
        resolver_url,
        dry_run: false,
        ..Config::test_default()
    };
    let state = ServerState::new(cfg).expect("server state");
    spawn_server(http::router(state)).await
}

async fn play_live_radio(orchestrator: &TestServer) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}/mcp/tools/play_live_radio", orchestrator.base_url))
        .json(&json!({ "station": "radio4", "heard_text": "play radio four" }))
        .send()
        .await
        .expect("POST response");
    let status = response.status();
    let envelope: Value = response.json().await.expect("json envelope");
    (status, envelope)
}

async fn orchestrator_health(orchestrator: &TestServer) -> Value {
    let response = reqwest::get(format!("{}/health", orchestrator.base_url))
        .await
        .expect("GET /health");
    assert_eq!(response.status(), StatusCode::OK, "/health HTTP status");
    response.json().await.expect("health json")
}

// spec: vm-service-health/orchestrator-proceeds-when-vpn-and-browser-are-both-ready
#[tokio::test]
async fn ready_resolver_is_delegated_to_without_a_health_call() {
    let (resolver, calls) = spawn_counting_resolver(200, contract("play/live-radio"), 200).await;
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;

    let (status, envelope) = play_live_radio(&orchestrator).await;

    assert_eq!(status, StatusCode::OK, "envelope {envelope}");
    assert_eq!(envelope["ok"], json!(true), "envelope {envelope}");
    assert_eq!(calls.play.load(Ordering::SeqCst), 1, "delegated to resolver /play");
    assert_eq!(calls.health.load(Ordering::SeqCst), 0, "resolver /health consulted");
}

// spec: vm-service-health/unreachable-resolver-health-does-not-gate-delegation
#[tokio::test]
async fn failing_resolver_health_is_reported_but_does_not_gate_delegation() {
    // Non-2xx /health: still delegated, and the request succeeds.
    let (resolver, calls) = spawn_counting_resolver(200, contract("play/live-radio"), 503).await;
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;

    let health = orchestrator_health(&orchestrator).await;
    assert_eq!(health["resolver"]["reachable"], json!(false), "health {health}");
    assert!(
        health["resolver"]["reason"].as_str().is_some_and(|r| !r.is_empty()),
        "non-2xx: resolver reason in {health}"
    );
    assert!(calls.health.load(Ordering::SeqCst) >= 1, "orchestrator /health probed resolver");

    let health_calls_before = calls.health.load(Ordering::SeqCst);
    let (status, envelope) = play_live_radio(&orchestrator).await;
    assert_eq!(status, StatusCode::OK, "non-2xx health: envelope {envelope}");
    assert_eq!(envelope["ok"], json!(true), "non-2xx health: envelope {envelope}");
    assert_eq!(calls.play.load(Ordering::SeqCst), 1, "non-2xx health: delegated anyway");
    assert_eq!(
        calls.health.load(Ordering::SeqCst),
        health_calls_before,
        "content request consulted resolver /health"
    );

    // Network error: nothing listens, /health says unreachable with a reason
    // and the content request fails with resolver_unreachable.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr = listener.local_addr().expect("listener addr");
    drop(listener);
    let orchestrator = spawn_orchestrator(format!("http://{addr}")).await;

    let health = orchestrator_health(&orchestrator).await;
    assert_eq!(health["resolver"]["reachable"], json!(false), "health {health}");
    assert!(
        health["resolver"]["reason"].as_str().is_some_and(|r| !r.is_empty()),
        "network error: resolver reason in {health}"
    );
    let (status, envelope) = play_live_radio(&orchestrator).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "network error: envelope {envelope}");
    assert_eq!(envelope["error"]["kind"], json!("resolver_unreachable"), "{envelope}");
}
