//! Spoken-confirmation tests for [`super::dispatch::dispatch_zone`]: the
//! light-control success/failure phrases go to live Piper (`/speak`), never
//! the satellite's canned pool, and the zone command is not gated on Piper.
//!
//! Piper's `/speak` synthesises and plays the WAV on the satellite's audio
//! output itself, so the exact `/speak` body is the observable dispatch
//! boundary for "submits ... to Piper and dispatches the resulting WAV".

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::routing::post;
use axum::{Json, Router};
use radiobox_voice::skill::IntentVia;
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::dispatch::dispatch_zone;
use super::tests_common::{fixture_zone_with_outcome, lights_ctx_with_tts, runtime_with};
use super::zone::{DeviceError, LightCommand, ZoneOutcome};

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// Piper stub recording every `/speak` body. When `gate` is set, the reply
/// is held until the test releases it (a fully cold Piper).
async fn piper_stub(gate: Option<Arc<Notify>>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let tracked = bodies.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            let gate = gate.clone();
            async move {
                if let Some(g) = gate {
                    g.notified().await;
                }
                tracked.lock().unwrap().push(body);
                Json(json!({
                    "success": true, "duration_ms": 1, "audio_out": "default",
                    "voice": "v", "chars": 1,
                }))
            }
        }),
    );
    (serve(router).await, bodies)
}

/// Satellite stub recording every `/play-canned/*` hit (must stay empty).
async fn satellite_stub() -> (String, Arc<Mutex<Vec<String>>>) {
    let canned = Arc::new(Mutex::new(Vec::new()));
    let tracked = canned.clone();
    let router = Router::new()
        .route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let tracked = tracked.clone();
                    async move {
                        tracked.lock().unwrap().push(id);
                        axum::http::StatusCode::ACCEPTED
                    }
                },
            ),
        )
        .route("/cancel-ack", post(|| async { axum::http::StatusCode::OK }));
    (serve(router).await, canned)
}

/// Poll (bounded) until Piper has received a `/speak` body; return the texts.
async fn spoken_texts(bodies: &Arc<Mutex<Vec<Value>>>) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        {
            let b = bodies.lock().unwrap();
            if !b.is_empty() {
                return b
                    .iter()
                    .map(|v| v["text"].as_str().unwrap_or("").to_string())
                    .collect();
            }
        }
        assert!(Instant::now() < deadline, "Piper never received /speak");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn run(
    outcome: ZoneOutcome,
    cmd: LightCommand,
) -> (Value, Vec<String>, Vec<String>, Vec<LightCommand>) {
    let (piper_url, bodies) = piper_stub(None).await;
    let (sat_url, canned) = satellite_stub().await;
    let (kitchen, log) = fixture_zone_with_outcome("kitchen", outcome);
    let runtime = runtime_with(vec![(vec!["kitchen"], kitchen.clone())]);
    let ctx = lights_ctx_with_tts(runtime, piper_url, sat_url);
    let result = dispatch_zone(&ctx, &kitchen, cmd, None, IntentVia::Llm)
        .await
        .result;
    let texts = spoken_texts(&bodies).await;
    let canned = canned.lock().unwrap().clone();
    let logged = log.lock().unwrap().clone();
    (result, texts, canned, logged)
}

// spec: spoken-response/success-template-synthesised-live
#[tokio::test]
async fn zone_success_speaks_zone_lights_state_via_live_piper() {
    for (cmd, state) in [(LightCommand::On, "on"), (LightCommand::Off, "off")] {
        let (result, texts, canned, logged) = run(
            ZoneOutcome::Ok {
                partial_failures: vec![],
            },
            cmd,
        )
        .await;
        assert_eq!(result["success"], true);
        assert_eq!(logged.len(), 1, "one zone command issued");
        assert_eq!(texts, vec![format!("kitchen lights {state}")]);
        assert!(
            canned.is_empty(),
            "never served from the canned pool: {canned:?}"
        );
    }
}

// spec: spoken-response/failure-template-synthesised-live
#[tokio::test]
async fn zone_all_failed_speaks_not_responding_via_live_piper() {
    let (result, texts, canned, _) = run(
        ZoneOutcome::AllFailed {
            errors: vec![DeviceError {
                device: "10.0.0.9".into(),
                reason: "timeout".into(),
            }],
        },
        LightCommand::On,
    )
    .await;
    assert_eq!(result["success"], false);
    assert_eq!(texts, vec!["kitchen lights aren't responding".to_string()]);
    assert!(
        canned.is_empty(),
        "never served from the canned pool: {canned:?}"
    );
}

// spec: spoken-response/piper-is-cold-but-the-lights-still-flip-on-time
#[tokio::test]
async fn cold_piper_does_not_gate_the_zone_command() {
    let gate = Arc::new(Notify::new());
    let (piper_url, bodies) = piper_stub(Some(gate.clone())).await;
    let (sat_url, _canned) = satellite_stub().await;
    let (kitchen, log) = fixture_zone_with_outcome(
        "kitchen",
        ZoneOutcome::Ok {
            partial_failures: vec![],
        },
    );
    let runtime = runtime_with(vec![(vec!["kitchen"], kitchen.clone())]);
    let ctx = lights_ctx_with_tts(runtime, piper_url, sat_url);

    // Piper never answers until released: dispatch must still complete.
    let outcome = tokio::time::timeout(
        Duration::from_secs(3),
        dispatch_zone(&ctx, &kitchen, LightCommand::On, None, IntentVia::Llm),
    )
    .await
    .expect("zone dispatch must not wait on a cold Piper");
    assert_eq!(outcome.result["success"], true);
    assert!(
        matches!(log.lock().unwrap().as_slice(), [LightCommand::On]),
        "relay flipped before Piper answered"
    );
    assert!(
        bodies.lock().unwrap().is_empty(),
        "Piper has not completed yet"
    );

    // Piper finishes its cold start: the confirmation still arrives later.
    gate.notify_one();
    assert_eq!(
        spoken_texts(&bodies).await,
        vec!["kitchen lights on".to_string()]
    );
}
