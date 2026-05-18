//! Integration test for the model-residency property after replacing
//! the 3-minute keep-alive ping loop with a one-shot startup warmup.
//!
//! Verifies the lost "first-tick fires immediately" property of the old
//! ping loop is preserved: the orchestrator's `prime_voice_model` task
//! POSTs exactly one request to Ollama's native `/api/chat` within a
//! short window of startup, carries the configured `keep_alive`, and
//! issues `think: false` (cheap warmup, no reasoning needed).
//!
//! See `tighten-voice-turn-latency-budget` design D3 + tasks 3.6 / 3.8.

use axum::{routing::post, Json, Router};
use radiobox_orchestrator::server::prime_voice_model;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread")]
async fn warmup_calls_native_chat_endpoint_once_within_seconds() {
    // Mock Ollama: counts hits to /api/chat and returns a minimal valid
    // native-shape response so the warmup function's status check passes.
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let tracked = captured.clone();
    let hit_count = Arc::new(AtomicUsize::new(0));
    let count_clone = hit_count.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            let count_clone = count_clone.clone();
            async move {
                count_clone.fetch_add(1, Ordering::SeqCst);
                *tracked.lock().unwrap() = Some(body);
                Json(json!({
                    "message": { "role": "assistant", "content": "ok" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let cfg = VoiceConfig {
        ollama_base_url: format!("http://{}", addr),
        model: "gemma4:e4b".to_string(),
        keep_alive: "24h".to_string(),
        request_timeout_secs: 5,
    };

    let start = std::time::Instant::now();
    let task = tokio::spawn(prime_voice_model(cfg));

    // Give the warmup up to 30s to land (matches tasks.md 3.8 "N = 30 s
    // feels safe; tune to actual cold-load"). In practice the mock
    // responds in microseconds.
    let elapsed_to_hit = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if hit_count.load(Ordering::SeqCst) >= 1 {
                return start.elapsed();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("warmup should hit /api/chat within 30 s of orchestrator start");

    task.await.expect("warmup task completes");

    // Single hit — replaces the pre-change ping loop's repeated cadence.
    assert_eq!(
        hit_count.load(Ordering::SeqCst),
        1,
        "warmup should POST exactly once at startup; got {}",
        hit_count.load(Ordering::SeqCst)
    );

    let body = captured.lock().unwrap().clone().expect("server got a body");
    assert_eq!(body["model"], json!("gemma4:e4b"));
    assert_eq!(body["keep_alive"], json!("24h"));
    assert_eq!(body["stream"], json!(false));
    // `think: false` is the right choice for warmup: it's a cheap load,
    // not a routing decision. Reasoning would waste prefill latency.
    assert_eq!(body["think"], json!(false));

    eprintln!(
        "warmup landed at /api/chat after {} ms",
        elapsed_to_hit.as_millis()
    );
}
