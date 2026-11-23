//! voice-timers: "stop" while a chime rings over playing radio silences the
//! chime only. The satellite `/chime/stop` is POSTed, the resolver `/stop`
//! is never called, and the radio's duck is undone by the chime task's own
//! restore step. The stop is resolved by the model (LLM fall-through path),
//! not the bare-"stop" playback regex.

mod http_common;

use axum::http::StatusCode;
use axum::routing::post;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Resolver stub that records the path of every request it receives. The
/// duck/restore bodies are opaque to the orchestrator (parsed as `Value`).
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let recorded = recorded.clone();
        async move {
            recorded.lock().unwrap().push(uri.path().to_string());
            axum::Json(json!({}))
        }
    });
    (spawn_server(router).await, calls)
}

/// Satellite stub whose `/chime/start` rings until `/chime/stop`, counting
/// both.
async fn spawn_ringing_satellite() -> (TestServer, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let stops = Arc::new(AtomicUsize::new(0));
    let notify = Arc::new(tokio::sync::Notify::new());
    let (s, n1) = (starts.clone(), notify.clone());
    let (t, n2) = (stops.clone(), notify.clone());
    let router = axum::Router::new()
        .route(
            "/chime/start",
            post(move || {
                let (s, n) = (s.clone(), n1.clone());
                async move {
                    let stopped = n.notified();
                    tokio::pin!(stopped);
                    stopped.as_mut().enable();
                    s.fetch_add(1, Ordering::SeqCst);
                    let _ = tokio::time::timeout(Duration::from_secs(10), stopped).await;
                    axum::Json(json!({ "completed": false, "interrupted": true, "played_ms": 1 }))
                }
            }),
        )
        .route(
            "/chime/stop",
            post(move || {
                let (t, n) = (t.clone(), n2.clone());
                async move {
                    t.fetch_add(1, Ordering::SeqCst);
                    n.notify_waiters();
                    axum::Json(json!({ "stopped": true }))
                }
            }),
        );
    (spawn_server(router).await, starts, stops)
}

/// Ollama stub that answers every `/api/chat` with a `playback_control`
/// (action=stop) tool call and counts the calls, so the test can prove the
/// turn was resolved by the model rather than the playback regex table.
async fn spawn_counting_ollama_stop() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let router = axum::Router::new()
        .route(
            "/api/tags",
            axum::routing::get(|| async { axum::Json(json!({ "models": [] })) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let counted = counted.clone();
                async move {
                    counted.fetch_add(1, Ordering::SeqCst);
                    axum::Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "playback_control",
                                    "arguments": { "action": "stop", "heard_text": UTTERANCE }
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(router).await, calls)
}

/// Not matched by the playback regex table (`^(?:stop|bye)$`), so the turn
/// falls through to the model, which resolves it to playback_control(stop).
const UTTERANCE: &str = "make it stop";

async fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let started = Instant::now();
    while !cond() {
        assert!(started.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// spec: voice-timers/stop-during-chime-silences-only-the-chime
#[tokio::test]
async fn stop_during_chime_silences_only_the_chime_and_restore_unducks_radio() {
    let _guard = env_guard();
    let (ollama, ollama_calls) = spawn_counting_ollama_stop().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (resolver, resolver_calls) = spawn_recording_resolver().await;
    let (satellite, starts, stops) = spawn_ringing_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    // A chime is ringing over the (ducked) radio.
    state.chime.fire();
    wait_until("chime ringing", || starts.load(Ordering::SeqCst) == 1).await;
    assert!(state.chime.is_active(), "chime must be active before the stop");
    assert_eq!(
        resolver_calls.lock().unwrap().clone(),
        vec!["/volume/duck".to_string()],
        "radio ducked under the chime"
    );

    let (status, body) = post_say_text(router(state.clone()), UTTERANCE).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        ollama_calls.load(Ordering::SeqCst) >= 1,
        "the utterance must be resolved by the model, not the playback regex"
    );
    assert_eq!(body["tool"], Value::String("silence_chime".into()));
    assert_eq!(stops.load(Ordering::SeqCst), 1, "satellite /chime/stop POSTed once");

    // The chime task's restore step un-ducks the radio.
    wait_until("restore", || {
        resolver_calls.lock().unwrap().iter().any(|p| p == "/volume/restore")
    })
    .await;
    wait_until("chime idle", || !state.chime.is_active()).await;
    assert_eq!(
        resolver_calls.lock().unwrap().clone(),
        vec!["/volume/duck".to_string(), "/volume/restore".to_string()],
        "radio keeps playing: no resolver /stop (or pause), only duck then restore"
    );
}
