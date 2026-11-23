//! Playback — the BBC MCP handlers forward to the resolver: `play_live_radio`
//! POSTs `{kind: live_radio, name}` to `/play` and maps the resolver's
//! envelope into `result` (no stream URL); `playback_control` pause/stop with
//! `current_provider == Bbc` POST to `/pause` / `/stop` and forward the
//! resolver's envelope into `result`.

mod mcp_contract_common;

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use mcp_contract_common::{json_post, lock_env, spawn_server, TestServer};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;

type Requests = Arc<Mutex<Vec<(String, Value)>>>;

const LEAKED_STREAM_URL: &str = "https://example.invalid/live/radio4.m3u8";

/// Resolver stub recording every POST (path, body) and answering from the
/// generated contracts.
async fn spawn_recording_resolver() -> (TestServer, Requests) {
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let router = Router::new()
        .route(
            "/play",
            post(|State(r): State<Requests>, Json(body): Json<Value>| async move {
                r.lock().unwrap().push(("/play".to_string(), body));
                // The resolver offers stream URLs, so the "no stream URL in
                // the MCP envelope" check proves the orchestrator drops them.
                Json(
                    contract("play/live-radio")
                        .adding_field("stream_url", json!(LEAKED_STREAM_URL))
                        .adding_field("url", json!(LEAKED_STREAM_URL)),
                )
            }),
        )
        .route(
            "/pause",
            post(|State(r): State<Requests>| async move {
                r.lock().unwrap().push(("/pause".to_string(), Value::Null));
                Json(contract("state/paused"))
            }),
        )
        .route(
            "/stop",
            post(|State(r): State<Requests>| async move {
                r.lock().unwrap().push(("/stop".to_string(), Value::Null));
                Json(contract("state/stopped"))
            }),
        )
        .with_state(requests.clone());
    (spawn_server(router).await, requests)
}

async fn spawn_orchestrator_with_state(resolver_url: String) -> (TestServer, Arc<ServerState>) {
    let cfg = Config {
        resolver_url,
        dry_run: false,
        tts_enabled: false,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer.json"),
        satellite_url: "http://127.0.0.1:8081".to_string(),
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        ..Config::test_default()
    };
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state.clone());
    (spawn_server(router).await, state)
}

fn assert_no_stream_url(body: &Value) {
    let text = body.to_string();
    for needle in ["http://", "https://", ".m3u8", ".mpd", "stream_url", "\"url\""] {
        assert!(!text.contains(needle), "MCP envelope must not carry a stream URL ({needle}): {body}");
    }
}

// spec: playback/play-live-radio-forwards-to-resolver-play
#[tokio::test]
async fn play_live_radio_posts_live_radio_play_and_maps_envelope_without_stream_url() {
    let _guard = lock_env();
    let (resolver, requests) = spawn_recording_resolver().await;
    let (orchestrator, _state) = spawn_orchestrator_with_state(resolver.base_url.clone()).await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({ "station": "radio4", "heard_text": "play radio 4" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // THEN the orchestrator POSTs {kind: live_radio, name: radio4} to /play.
    let sent = requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "exactly one resolver call: {sent:?}");
    assert_eq!(sent[0].0, "/play");
    assert_eq!(sent[0].1["kind"], "live_radio", "{:?}", sent[0].1);
    assert_eq!(sent[0].1["name"], "radio4", "{:?}", sent[0].1);

    // AND the resolver's envelope is forwarded into `result`.
    let resolver_envelope = contract("play/live-radio");
    assert_eq!(body["ok"], Value::Bool(true), "{body}");
    assert_eq!(body["tool"], "play_live_radio", "{body}");
    assert_eq!(body["error"], Value::Null, "{body}");
    for field in ["state", "title", "source"] {
        assert_eq!(body["result"][field], resolver_envelope[field], "result.{field}: {body}");
    }
    assert_eq!(body["result"]["station_id"], "radio4", "{body}");

    // AND the MCP envelope does not contain a stream URL, although the
    // resolver's reply offered one.
    assert!(!body.to_string().contains(LEAKED_STREAM_URL), "{body}");
    assert_no_stream_url(&body);
}

// spec: playback/playback-control-forwards-pause-stop-to-resolver-when-current-provider-is-bbc
#[tokio::test]
async fn playback_control_pause_and_stop_forward_to_resolver_when_provider_is_bbc() {
    let _guard = lock_env();
    let (resolver, requests) = spawn_recording_resolver().await;
    let (orchestrator, state) = spawn_orchestrator_with_state(resolver.base_url.clone()).await;

    // WHEN current_provider == Bbc (set explicitly, not left to the default).
    state.playback.switch_provider(Provider::Bbc).await;
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "pause", "heard_text": "pause" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    {
        let sent = requests.lock().unwrap();
        assert_eq!(sent.len(), 1, "pause = one resolver call: {sent:?}");
        assert_eq!(sent[0].0, "/pause");
    }
    // AND the resolver's response is forwarded into the MCP envelope.
    assert_eq!(body["ok"], Value::Bool(true), "{body}");
    assert_eq!(body["tool"], "playback_control", "{body}");
    // The typed envelope carries state/title/source/ids; each must be the
    // resolver's value.
    let paused = contract("state/paused");
    for field in ["state", "title", "source", "episode_pid", "programme_id"] {
        assert_eq!(body["result"][field], paused[field], "result.{field}: {body}");
    }

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({ "action": "stop", "heard_text": "stop" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sent = requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "stop = one more resolver call: {sent:?}");
    assert_eq!(sent[1].0, "/stop");
    assert_eq!(body["ok"], Value::Bool(true), "{body}");
    assert_eq!(body["result"]["state"], contract("state/stopped")["state"], "{body}");
}
