//! `/say "stop"` with TTS enabled: the "Stopped" confirmation and the
//! resolver `/stop` call run as one concurrent unit, so the turn costs
//! roughly the longer of the two rather than their sum.
//!
//! The rig is a rendezvous: the satellite's `/play-canned/stopped` (the
//! confirmation) and the resolver's `/stop` each wait, against a bounded
//! deadline, for the other to have arrived, then hold for `HOLD`. Run one
//! after the other, the first would time out waiting and the turn would
//! take at least the deadline.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

/// How long each side keeps its call open once both have arrived.
const HOLD: Duration = Duration::from_millis(1500);
/// How long each side waits for the other before giving up.
const RENDEZVOUS: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Calls {
    canned_started: Vec<String>,
    canned_finished: bool,
    stop_started: usize,
    /// Did `/stop` arrive while the confirmation was still in flight?
    stop_saw_confirmation_in_flight: Vec<bool>,
    /// Did the confirmation see `/stop` arrive while it was in flight?
    confirmation_saw_stop: Vec<bool>,
}

type Shared = Arc<Mutex<Calls>>;

async fn wait_for(calls: &Shared, cond: impl Fn(&Calls) -> bool) -> bool {
    let deadline = Instant::now() + RENDEZVOUS;
    loop {
        if cond(&calls.lock().unwrap()) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn spawn_satellite(calls: Shared) -> TestServer {
    let router = Router::new().route(
        "/play-canned/:id",
        post(move |Path(id): Path<String>| {
            let calls = calls.clone();
            async move {
                calls.lock().unwrap().canned_started.push(id);
                let seen = wait_for(&calls, |c| c.stop_started > 0).await;
                tokio::time::sleep(HOLD).await;
                let mut guard = calls.lock().unwrap();
                guard.confirmation_saw_stop.push(seen);
                guard.canned_finished = true;
                StatusCode::ACCEPTED
            }
        }),
    );
    spawn_server(router).await
}

async fn spawn_resolver(calls: Shared) -> TestServer {
    let router = Router::new().route(
        "/stop",
        post(move || {
            let calls = calls.clone();
            async move {
                let in_flight = {
                    let mut guard = calls.lock().unwrap();
                    guard.stop_started += 1;
                    !guard.canned_finished
                };
                let seen = wait_for(&calls, |c| !c.canned_started.is_empty()).await;
                tokio::time::sleep(HOLD).await;
                calls
                    .lock()
                    .unwrap()
                    .stop_saw_confirmation_in_flight
                    .push(in_flight && seen);
                (StatusCode::OK, Json(contract("state/stopped"))).into_response()
            }
        }),
    );
    spawn_server(router).await
}

// spec: spoken-response/stop-command-speaks-concurrently-with-the-stop-call
#[tokio::test]
async fn say_stop_speaks_stopped_concurrently_with_resolver_stop() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "playback_control",
        json!({ "action": "stop", "heard_text": "stop" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let calls: Shared = Arc::default();
    let satellite = spawn_satellite(calls.clone()).await;
    let resolver = spawn_resolver(calls.clone()).await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.tts_enabled = true;
    cfg.satellite_url = satellite.base_url.clone();
    cfg.resolver_url = resolver.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    assert!(!state.chime.is_active());
    let app = router(state);

    let started = Instant::now();
    let (status, body) = post_say_text(app, "stop").await;
    let elapsed = started.elapsed();

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], Value::String("playback_control".into()), "body: {body}");
    assert_eq!(body["result"]["action"], Value::String("stop".into()), "body: {body}");

    let snap = calls.lock().unwrap();
    // The "Stopped" confirmation was spoken (its canned clip) ...
    assert_eq!(snap.canned_started, vec!["stopped".to_string()], "confirmation clip");
    // ... and the resolver stop call was made, once.
    assert_eq!(snap.stop_started, 1, "exactly one resolver /stop");
    // Both were in flight together: each saw the other arrive.
    assert_eq!(snap.confirmation_saw_stop, vec![true], "confirmation overlapped /stop");
    // The stop call began before the confirmation had completed.
    assert_eq!(
        snap.stop_saw_confirmation_in_flight,
        vec![true],
        "/stop must begin while the confirmation is still in flight"
    );
    // Wall clock ≈ max(HOLD, HOLD), well short of the sum.
    assert!(
        elapsed < HOLD * 2,
        "turn took {elapsed:?}; sequential would be at least {:?}",
        HOLD * 2
    );
}
