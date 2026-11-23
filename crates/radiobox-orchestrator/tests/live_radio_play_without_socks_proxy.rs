//! Live radio — with no SSH SOCKS tunnel configured (`socks_proxy: None`,
//! `SOCKS_PROXY` unset), `play_live_radio` still forwards the station name to
//! the resolver's `/play` and succeeds; it never fails with a "SOCKS proxy"
//! resolution error.

mod mcp_contract_common;

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use mcp_contract_common::{json_post, lock_env, spawn_server};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;

type Requests = Arc<Mutex<Vec<Value>>>;

// spec: live-radio/socks-proxy-absence-does-not-block-live-radio-resolution
#[tokio::test]
async fn play_radio4_forwards_station_to_resolver_without_socks_proxy() {
    let _guard = lock_env();
    let prev = std::env::var("SOCKS_PROXY").ok();
    std::env::remove_var("SOCKS_PROXY");

    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let resolver = spawn_server(
        Router::new()
            .route(
                "/play",
                post(|State(r): State<Requests>, Json(body): Json<Value>| async move {
                    r.lock().unwrap().push(body);
                    Json(contract("play/live-radio"))
                }),
            )
            .with_state(requests.clone()),
    )
    .await;

    // WHEN the SSH SOCKS tunnel is not running: no proxy configured at all.
    let cfg = Config {
        resolver_url: resolver.base_url.clone(),
        socks_proxy: None,
        dry_run: false,
        tts_enabled: false,
        ..Config::test_default()
    };
    assert!(cfg.socks_proxy.is_none());
    let state = ServerState::new(cfg).expect("server state");
    let orchestrator = spawn_server(http::router(state)).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "radio4", "heard_text": "play radio 4" }),
    )
    .await;

    if let Some(v) = prev {
        std::env::set_var("SOCKS_PROXY", v);
    }

    // THEN the station name "radio4" is forwarded to the resolver.
    let sent = requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "exactly one /play call: {sent:?}");
    assert_eq!(sent[0]["kind"], "live_radio", "{:?}", sent[0]);
    assert_eq!(sent[0]["name"], "radio4", "{:?}", sent[0]);

    // AND the command does not fail with a SOCKS resolution error.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], Value::Bool(true), "{body}");
    assert_eq!(body["error"], Value::Null, "{body}");
    assert!(!body.to_string().to_lowercase().contains("socks"), "{body}");
}
