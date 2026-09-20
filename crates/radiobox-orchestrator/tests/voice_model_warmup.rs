//! Integration test for the background inference-warmth loop that keeps
//! the Mac Studio gemma + whisper ASR services resident.
//!
//! Verifies the properties the cold-start incident requires:
//!   * gemma is warmed at startup (first tick fires immediately) via
//!     Ollama's native `/api/chat`, carrying the configured `keep_alive`
//!     and `think: false` (cheap load, no reasoning) — so a once-resident
//!     model stays loaded and each subsequent tick is a no-op (task 2.4);
//!   * the loop is *recurring*, not boot-only — a later tick fires so a
//!     Mac Studio service started after the orchestrator recovers;
//!   * every tick is *non-fatal* — an unreachable ASR server is logged and
//!     ignored, and the gemma warm keeps happening on the next tick.
//!
//! See `voice-reliability-cold-start` design D1/D2 and tasks 2.1–2.4.

use axum::{routing::post, Json, Router};
use radiobox_asr_client::AsrClient;
use radiobox_orchestrator::server::warm_inference_services;
use radiobox_voice::ollama::WarmPrefix;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread")]
async fn warm_loop_warms_gemma_at_startup_recurs_and_tolerates_unreachable_asr() {
    // Mock Ollama: counts hits to /api/chat and captures the last body so
    // we can assert the warmup shape. ASR is pointed at an unbound port so
    // its warm always errors — proving the tick is non-fatal.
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
    // Unbound port → every ASR warm errors (Unavailable). The loop must
    // log and carry on warming gemma regardless.
    let asr = Arc::new(AsrClient::new("http://127.0.0.1:1").expect("URL parses"));

    // Short interval so we observe multiple ticks quickly. The loop runs
    // forever, so spawn-and-abort rather than awaiting it.
    let handle = tokio::spawn(warm_inference_services(
        cfg,
        asr,
        Duration::from_millis(100),
        None,
    ));

    // Recurring: expect at least 2 gemma warms within a few intervals
    // (first tick is immediate). If the loop were boot-only or died on the
    // ASR error, we'd never reach 2.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if hit_count.load(Ordering::SeqCst) >= 2 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("gemma should be warmed on at least two ticks (recurring + non-fatal)");

    handle.abort();

    let body = captured.lock().unwrap().clone().expect("server got a body");
    assert_eq!(body["model"], json!("gemma4:e4b"));
    // keep_alive forwarded → once resident, ticks are no-ops (task 2.4).
    assert_eq!(body["keep_alive"], json!("24h"));
    assert_eq!(body["stream"], json!(false));
    // `think: false` — cheap load, not a routing decision.
    assert_eq!(body["think"], json!(false));
}

/// The warm tick must carry the REAL aggregator prefix (system prompt +
/// tool schemas), not a bare "ping": on the M1 Max Mac Studio gemma
/// prefills at ~700 tok/s, so the ~9.7k-token aggregator prompt cold takes
/// ~14 s and blows the intent deadline (three spoken `ollama_unreachable`
/// failures on 2026-09-15). Only a warm whose prefix matches keeps the
/// runner's prefix cache holding those tokens between turns.
#[tokio::test(flavor = "multi_thread")]
async fn warm_loop_sends_the_aggregator_prefix_so_the_kv_cache_stays_hot() {
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let tracked = captured.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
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
    let asr = Arc::new(AsrClient::new("http://127.0.0.1:1").expect("URL parses"));
    let tools = vec![json!({
        "type": "function",
        "function": { "name": "play_bbc", "parameters": { "type": "object" } }
    })];
    let prefix = WarmPrefix {
        system_prompt: "AGGREGATOR SYSTEM PROMPT".to_string(),
        tools: tools.clone(),
    };

    let handle = tokio::spawn(warm_inference_services(
        cfg,
        asr,
        Duration::from_millis(100),
        Some(Arc::new(prefix)),
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while captured.lock().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("gemma warm should fire at startup");
    handle.abort();

    let body = captured.lock().unwrap().clone().expect("server got a body");
    // Same request shape as `ollama::chat` up to the user turn, so the
    // rendered template prefix is byte-identical and the cache matches.
    assert_eq!(body["messages"][0]["role"], json!("system"));
    assert_eq!(
        body["messages"][0]["content"],
        json!("AGGREGATOR SYSTEM PROMPT")
    );
    assert_eq!(body["tools"], json!(tools));
    assert_eq!(body["think"], json!(false));
    assert_eq!(body["keep_alive"], json!("24h"));
    // One token: we want the prefill, not an answer.
    assert_eq!(body["options"]["num_predict"], json!(1));
}
