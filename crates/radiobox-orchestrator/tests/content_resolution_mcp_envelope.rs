//! content-resolution: the MCP `play_live_radio` envelope keeps its shape
//! when the orchestrator delegates to the resolver's `POST /play`.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::routing::post;
use axum::{Json, Router};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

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

type Requests = Arc<Mutex<Vec<(String, Value)>>>;

/// Resolver stub: records every request as (path, body). `/play` answers
/// with the resolver's real live-radio contract body.
async fn spawn_resolver() -> (TestServer, Requests) {
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let router = Router::new()
        .route(
            "/play",
            post(
                |State(reqs): State<Requests>, Json(body): Json<Value>| async move {
                    reqs.lock().unwrap().push(("/play".to_string(), body));
                    (StatusCode::OK, Json(contract("play/live-radio")))
                },
            ),
        )
        .fallback(
            |State(reqs): State<Requests>, uri: Uri, body: String| async move {
                let body = serde_json::from_str(&body).unwrap_or(Value::Null);
                reqs.lock().unwrap().push((uri.path().to_string(), body));
                (StatusCode::OK, Json(json!({})))
            },
        )
        .with_state(requests.clone());
    (spawn_server(router).await, requests)
}

// spec: content-resolution-service/orchestrator-mcp-envelope-shape-is-unchanged-for-callers
// spec: content-resolution/mcp-envelope-shape-is-unchanged
#[tokio::test]
async fn play_live_radio_posts_live_radio_kind_and_returns_the_slice5_envelope() {
    let (resolver, requests) = spawn_resolver().await;
    let cfg = Config {
        resolver_url: resolver.base_url.clone(),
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
    assert_eq!(response.status(), StatusCode::OK);
    let envelope: Value = response.json().await.expect("json envelope");

    // THEN: exactly { kind: live_radio, name: radio4 } posted to /play.
    let plays: Vec<Value> = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path == "/play")
        .map(|(_, body)| body.clone())
        .collect();
    assert_eq!(plays, vec![json!({ "kind": "live_radio", "name": "radio4" })]);

    // AND: the envelope is exactly { ok, tool, result, error }.
    let keys: Vec<&str> = envelope
        .as_object()
        .expect("envelope object")
        .keys()
        .map(String::as_str)
        .collect();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(keys, vec!["error", "ok", "result", "tool"]);
    assert_eq!(envelope["ok"], Value::Bool(true));
    assert_eq!(envelope["tool"], json!("play_live_radio"));
    assert_eq!(envelope["error"], Value::Null);

    // The result maps the resolver's playback reply into the slice-5 fields:
    // exactly these keys, live radio carrying `station_id` and no `programme`.
    let resolver_body = contract("play/live-radio");
    assert_eq!(
        envelope["result"],
        json!({
            "heard_text": "play radio four",
            "title": resolver_body["title"],
            "tier": Value::Null,
            "source": resolver_body["source"],
            "state": resolver_body["state"],
            "station_id": "radio4",
            "programme": Value::Null,
        })
    );
}
