//! content-resolution: a failed resolver call (timeout, refused connection,
//! non-2xx) surfaces in the MCP envelope as a typed error, driven end to end
//! through `POST /mcp/tools/play_live_radio`.

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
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

/// Resolver stub whose `/play` answers with `status` and the raw `body`.
async fn spawn_failing_resolver(status: u16, body: String) -> TestServer {
    let status = StatusCode::from_u16(status).expect("status");
    let router = Router::new().route(
        "/play",
        post(move || {
            let body = body.clone();
            async move {
                (
                    status,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    body,
                )
            }
        }),
    );
    spawn_server(router).await
}

/// Calls `play_live_radio` on an orchestrator pointed at `resolver_url`;
/// returns the HTTP status and the envelope.
async fn play_live_radio_against(resolver_url: String) -> (StatusCode, Value) {
    let cfg = Config {
        resolver_url,
        dry_run: false,
        ..Config::test_default()
    };
    let state = ServerState::new(cfg).expect("server state");
    let orchestrator = spawn_server(http::router(state)).await;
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

fn assert_error_envelope(
    case: &str,
    (status, envelope): &(StatusCode, Value),
    kind: &str,
    expected_status: StatusCode,
) {
    assert_eq!(*status, expected_status, "{case}: HTTP status");
    assert_eq!(envelope["ok"], json!(false), "{case}: ok");
    assert_eq!(envelope["error"]["kind"], json!(kind), "{case}: error.kind in {envelope}");
}

/// A typed resolver error body: the contract error body with its kind swapped.
fn typed_error_body(kind: &str) -> Value {
    let base = contract("errors/upstream_bad");
    let message = base["error"]["message"].clone();
    base.with_field("error", json!({ "kind": kind, "message": message }))
}

// spec: content-resolution/resolver-unreachable-surfaces-as-a-typed-error
#[tokio::test]
async fn connection_refused_resolver_surfaces_as_resolver_unreachable_503() {
    // A port that was bound and released: nothing listens there.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr = listener.local_addr().expect("listener addr");
    drop(listener);

    let outcome = play_live_radio_against(format!("http://{addr}")).await;
    assert_error_envelope(
        "connect refused",
        &outcome,
        "resolver_unreachable",
        StatusCode::SERVICE_UNAVAILABLE,
    );
}

/// The resolver accepts the connection and never answers: the orchestrator's
/// resolver client gives up at its 30 s timeout and reports unreachable.
// spec: content-resolution/resolver-unreachable-surfaces-as-a-typed-error
#[tokio::test]
async fn timed_out_resolver_surfaces_as_resolver_unreachable_503() {
    let router = Router::new().route(
        "/play",
        post(|| async {
            std::future::pending::<()>().await;
            StatusCode::OK
        }),
    );
    let resolver = spawn_server(router).await;

    let outcome = play_live_radio_against(resolver.base_url.clone()).await;
    assert_error_envelope(
        "timeout",
        &outcome,
        "resolver_unreachable",
        StatusCode::SERVICE_UNAVAILABLE,
    );
}

// spec: content-resolution/resolver-unreachable-surfaces-as-a-typed-error
#[tokio::test]
async fn typed_resolver_error_bodies_map_to_their_envelope_kinds() {
    let cases: Vec<(&str, u16, Value, &str, StatusCode)> = vec![
        (
            "unknown_entity",
            404,
            contract("errors/unknown_entity"),
            "unknown_entity",
            StatusCode::NOT_FOUND,
        ),
        (
            "upstream_bad",
            502,
            contract("errors/upstream_bad"),
            "resolve_failed",
            StatusCode::BAD_GATEWAY,
        ),
        (
            "validation",
            400,
            contract("errors/validation"),
            "validation",
            StatusCode::BAD_REQUEST,
        ),
        (
            "tier_exhausted",
            422,
            typed_error_body("tier_exhausted"),
            "resolve_failed",
            StatusCode::BAD_GATEWAY,
        ),
        (
            // No geo kind on the wire: a VPN outage reads as unreachable.
            "vpn_unavailable",
            503,
            typed_error_body("vpn_unavailable"),
            "resolver_unreachable",
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            "browser_unavailable",
            503,
            typed_error_body("browser_unavailable"),
            "resolver_unreachable",
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            // A typed body wins over its status: 500 alone would be unreachable.
            "typed body on 500",
            500,
            contract("errors/unknown_entity"),
            "unknown_entity",
            StatusCode::NOT_FOUND,
        ),
    ];
    for (case, status, body, kind, expected_status) in cases {
        let resolver = spawn_failing_resolver(status, body.to_string()).await;
        let outcome = play_live_radio_against(resolver.base_url.clone()).await;
        assert_error_envelope(case, &outcome, kind, expected_status);
    }
}

// spec: content-resolution/resolver-unreachable-surfaces-as-a-typed-error
#[tokio::test]
async fn unparseable_non_2xx_bodies_map_by_status() {
    let cases: Vec<(u16, &str, StatusCode)> = vec![
        (401, "unknown_entity", StatusCode::NOT_FOUND),
        (403, "unknown_entity", StatusCode::NOT_FOUND),
        (404, "unknown_entity", StatusCode::NOT_FOUND),
        (422, "resolve_failed", StatusCode::BAD_GATEWAY),
        (502, "resolve_failed", StatusCode::BAD_GATEWAY),
        (500, "resolver_unreachable", StatusCode::SERVICE_UNAVAILABLE),
        (503, "resolver_unreachable", StatusCode::SERVICE_UNAVAILABLE),
        (418, "resolver_unreachable", StatusCode::SERVICE_UNAVAILABLE),
    ];
    for (status, kind, expected_status) in cases {
        let resolver = spawn_failing_resolver(status, "<html>gateway says no</html>".into()).await;
        let outcome = play_live_radio_against(resolver.base_url.clone()).await;
        assert_error_envelope(&format!("bad body on {status}"), &outcome, kind, expected_status);
    }
}
