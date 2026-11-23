//! wake-word-loop: the orchestrator side of a wake dispatch.
//!
//! - `/listening/start` (the satellite's wake-detect call) mints a strictly
//!   greater epoch for every wake, which the satellite echoes on `/listen`.
//! - The echoed epoch is stamped on the `orch.recv` span beside `turn_id`.
//! - A `source=wakeword` capture runs the standard voice pipeline through to
//!   resolver playback, identically with or without the additive epoch field.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_common::TURN_ID_HEADER;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

/// A `/listen` multipart body as the satellite's `dispatch()` builds it:
/// the WAV, then the text fields in order.
fn wake_listen_request(boundary: &str, fields: &[(&str, &str)], turn_id: &str) -> Request<Body> {
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"capture.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n"
    );
    for (name, value) in fields {
        body.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        ));
    }
    body.push_str(&format!("--{boundary}--\r\n"));
    Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(TURN_ID_HEADER, turn_id)
        .body(Body::from(body))
        .expect("listen request")
}

const WAKE_FIELDS: [(&str, &str); 4] = [
    ("source", "wakeword"),
    ("capture_ms", "4000"),
    ("wake_confidence", "0.9100"),
    ("wake_model", "hey_jarvis"),
];

fn with_epoch(epoch: &str) -> Vec<(&str, &str)> {
    let mut fields = WAKE_FIELDS.to_vec();
    fields.push(("epoch", epoch));
    fields
}

struct OllamaEnv(Option<String>);

impl OllamaEnv {
    fn set(url: &str) -> Self {
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", url);
        OllamaEnv(previous)
    }
}

impl Drop for OllamaEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(previous) => std::env::set_var("OLLAMA_BASE_URL", previous),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

// spec: wake-word-loop/each-wake-dispatch-carries-an-increasing-epoch
#[tokio::test]
async fn each_wake_listening_start_mints_a_strictly_greater_epoch() {
    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state);

    let mut epochs = Vec::new();
    for _ in 0..3 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/listening/start")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("listening/start");
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
                .expect("json");
        epochs.push(
            body["result"]["epoch"]
                .as_u64()
                .unwrap_or_else(|| panic!("listening/start must carry the epoch: {body}")),
        );
    }
    assert!(epochs[0] > 0, "a wake epoch is stamped (non-zero): {epochs:?}");
    assert!(
        epochs.windows(2).all(|w| w[1] > w[0]),
        "each superseding wake must get a strictly greater epoch: {epochs:?}"
    );
}

// spec: wake-word-loop/each-wake-dispatch-carries-an-increasing-epoch
#[tokio::test]
async fn wake_listen_epoch_is_on_the_recv_span_beside_turn_id() {
    let _guard = env_guard();
    let _ollama = OllamaEnv::set("http://127.0.0.1:1");
    let app = router(ServerState::new(test_config()).expect("server state"));
    let turn_id = "6f1c1d3e-0000-4000-8000-00000000e70c";

    test_capture_start();
    let _response = app
        .oneshot(wake_listen_request("wwl-epoch-span", &with_epoch("7"), turn_id))
        .await
        .expect("listen");
    let lines = test_capture_take();

    let recv: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["stage"] == "orch.recv")
        .collect();
    assert_eq!(recv.len(), 1, "one orch.recv span; lines={lines:?}");
    assert_eq!(recv[0]["turn_id"].as_str(), Some(turn_id));
    assert_eq!(
        recv[0]["attrs"]["epoch"].as_i64(),
        Some(7),
        "the dispatched epoch must sit on the span beside turn_id: {}",
        recv[0]
    );
}

/// Ollama stub: every `/api/chat` routes to `play_live_radio` Radio 4.
async fn spawn_ollama_play_radio4() -> TestServer {
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(|| async {
                Json(json!({
                    "message": {
                        "role": "assistant",
                        "tool_calls": [{
                            "function": {
                                "name": "play_live_radio",
                                "arguments": {
                                    "station": "bbc_radio_fourfm",
                                    "heard_text": "play radio 4"
                                }
                            }
                        }]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
    spawn_server(router).await
}

/// Resolver stub: `/play` answers with the real live-radio contract body and
/// records each request body.
async fn spawn_play_recording_resolver() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let plays = Arc::new(Mutex::new(Vec::new()));
    let recorded = plays.clone();
    let router = Router::new().route(
        "/play",
        post(move |Json(body): Json<Value>| {
            let recorded = recorded.clone();
            async move {
                recorded.lock().unwrap().push(body);
                (StatusCode::OK, Json(contract("play/live-radio")))
            }
        }),
    );
    (spawn_server(router).await, plays)
}

/// Run one wake capture through `/listen` against fresh stubs; return the
/// status, the envelope, and the resolver `/play` bodies it caused.
async fn run_wake_turn(fields: &[(&str, &str)], boundary: &str) -> (StatusCode, Value, Vec<Value>) {
    let ollama = spawn_ollama_play_radio4().await;
    let _ollama = OllamaEnv::set(&ollama.base_url);
    let (resolver, plays) = spawn_play_recording_resolver().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    let app = router(ServerState::new(cfg).expect("server state"));

    let response = app
        .oneshot(wake_listen_request(boundary, fields, "6f1c1d3e-0000-4000-8000-0000000000aa"))
        .await
        .expect("listen");
    let status = response.status();
    let envelope: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
            .expect("listen json");
    let plays = plays.lock().unwrap().clone();
    (status, envelope, plays)
}

// spec: wake-word-loop/successful-dispatch-produces-playback
#[tokio::test]
async fn wake_dispatch_plays_radio_4_identically_with_or_without_the_epoch() {
    let _guard = env_guard();

    let (status_plain, envelope_plain, plays_plain) =
        run_wake_turn(&WAKE_FIELDS, "wwl-plain").await;
    let (status_epoch, envelope_epoch, plays_epoch) =
        run_wake_turn(&with_epoch("3"), "wwl-epoch").await;

    // The standard pipeline ran and returned its envelope ...
    assert_eq!(status_plain, StatusCode::OK, "envelope: {envelope_plain}");
    assert_eq!(envelope_plain["tool"], "play_live_radio", "envelope: {envelope_plain}");
    assert_eq!(envelope_plain["result"]["state"], "playing", "envelope: {envelope_plain}");
    assert_eq!(envelope_plain["result"]["title"], "Radio 4", "envelope: {envelope_plain}");
    // ... and the resolver was asked to start Radio 4.
    assert_eq!(plays_plain.len(), 1, "one resolver /play: {plays_plain:?}");
    assert!(
        plays_plain[0].to_string().contains("bbc_radio_fourfm"),
        "resolver /play must name Radio 4: {}",
        plays_plain[0]
    );

    // The epoch-stamped capture takes exactly the same path.
    assert_eq!(status_epoch, status_plain);
    assert_eq!(envelope_epoch, envelope_plain);
    assert_eq!(plays_epoch, plays_plain);
}
