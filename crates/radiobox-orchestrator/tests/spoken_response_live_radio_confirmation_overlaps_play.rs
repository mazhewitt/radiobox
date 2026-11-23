//! Spoken response — a voice live-radio command speaks its confirmation
//! concurrently with the resolver `/play` call, and the `/say` response
//! waits for both arms.
//!
//! Each stub holds its request for `ARM_HOLD` and records when it started
//! and finished, so the test can see the two arms overlap and compare the
//! response wall-clock against `max` and `sum` of the arm durations.

mod mcp_contract_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::resolve::contracts::contract;
use serde_json::{json, Value};

use mcp_contract_common::{
    json_post, lock_env, spawn_ollama_tool_stub, spawn_orchestrator_with_options, spawn_server,
    EnvGuard, TestServer,
};

const ARM_HOLD: Duration = Duration::from_millis(700);

#[derive(Default, Clone, Copy)]
struct ArmTimes {
    start: Option<Instant>,
    end: Option<Instant>,
}

type Arm = Arc<Mutex<ArmTimes>>;
type Bodies = Arc<Mutex<Vec<Value>>>;

async fn hold_and_record(arm: &Arm) {
    arm.lock().unwrap().start = Some(Instant::now());
    tokio::time::sleep(ARM_HOLD).await;
    arm.lock().unwrap().end = Some(Instant::now());
}

async fn spawn_slow_tts(arm: Arm, texts: Bodies) -> TestServer {
    let router = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(json!({
                    "ready": true,
                    "audio_out": "null",
                    "model_path": "/piper/en_US-amy-low.onnx",
                    "voice": "en_US-amy-low"
                }))
            }),
        )
        .route(
            "/speak",
            post(move |Json(body): Json<Value>| {
                let arm = arm.clone();
                let texts = texts.clone();
                async move {
                    texts.lock().unwrap().push(body.clone());
                    hold_and_record(&arm).await;
                    let chars = body["text"].as_str().unwrap_or("").chars().count();
                    Json(json!({
                        "success": true,
                        "duration_ms": ARM_HOLD.as_millis() as u64,
                        "audio_out": "null",
                        "voice": "en_US-amy-low",
                        "chars": chars
                    }))
                }
            }),
        );
    spawn_server(router).await
}

async fn spawn_slow_resolver(arm: Arm, bodies: Bodies) -> TestServer {
    let router = Router::new()
        .route(
            "/health",
            get(|| async { (StatusCode::OK, Json(json!({ "ok": true }))) }),
        )
        .route(
            "/play",
            post(move |Json(body): Json<Value>| {
                let arm = arm.clone();
                let bodies = bodies.clone();
                async move {
                    bodies.lock().unwrap().push(body);
                    hold_and_record(&arm).await;
                    (StatusCode::OK, Json(contract("play/live-radio")))
                }
            }),
        );
    spawn_server(router).await
}

// spec: spoken-response/voice-live-radio-command-speaks-concurrently-with-playback-start
#[tokio::test]
async fn say_play_radio_4_confirmation_overlaps_resolver_play_and_response_waits_for_both() {
    let _guard = lock_env();

    let tts_arm: Arm = Arc::default();
    let play_arm: Arm = Arc::default();
    let spoken: Bodies = Arc::default();
    let plays: Bodies = Arc::default();
    let tts = spawn_slow_tts(tts_arm.clone(), spoken.clone()).await;
    let resolver = spawn_slow_resolver(play_arm.clone(), plays.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play Radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator =
        spawn_orchestrator_with_options(resolver.base_url.clone(), false, tts.base_url.clone(), true)
            .await;

    let (status, body) =
        json_post(&orchestrator.base_url, "/say", json!({ "text": "play Radio 4" })).await;
    let responded = Instant::now();

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], Value::String("play_live_radio".into()), "body: {body}");
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true), "body: {body}");
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true), "body: {body}");

    let plays = plays.lock().unwrap().clone();
    assert_eq!(plays.len(), 1, "exactly one resolver /play: {plays:?}");
    assert!(
        plays[0].to_string().contains("bbc_radio_fourfm"),
        "/play targets bbc_radio_fourfm: {}",
        plays[0]
    );
    assert_eq!(spoken.lock().unwrap().len(), 1, "exactly one confirmation spoken");

    let tts_times = *tts_arm.lock().unwrap();
    let play_times = *play_arm.lock().unwrap();
    let (tts_start, tts_end) = (tts_times.start.unwrap(), tts_times.end.expect("tts completed"));
    let (play_start, play_end) = (play_times.start.unwrap(), play_times.end.expect("play completed"));

    // Single structured-concurrency unit: both arms are in flight at once.
    assert!(play_start < tts_end, "resolver /play began before the confirmation completed");
    assert!(tts_start < play_end, "confirmation began before resolver /play completed");

    // Response only after both arms complete.
    assert!(responded >= tts_end, "response sent before the TTS arm completed");
    assert!(responded >= play_end, "response sent before the resolver arm completed");

    // Wall-clock ~ max(tts, resolve), not their sum.
    let first_start = tts_start.min(play_start);
    let wall = responded - first_start;
    assert!(wall >= ARM_HOLD, "wall {wall:?} below one arm");
    assert!(wall < ARM_HOLD * 2, "wall {wall:?} is the sum of the arms, not the max");
}
