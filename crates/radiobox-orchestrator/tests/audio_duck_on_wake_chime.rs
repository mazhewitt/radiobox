//! audio-duck-on-wake: a wake while a timer chime fires. The orchestrator
//! instructs the satellite to attenuate the chime (`/chime/duck`) instead of
//! pausing the resolver, and answers `{paused: false, chime_ducked: true}`
//! whatever the satellite's backend does with the duck (on aplay it silences
//! the chime via `/chime/stop`; see satellite/tests/test_audio_duck_on_wake.py).

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tower::util::ServiceExt;

/// Satellite stub: `/chime/start` rings until the test ends; `/chime/duck`
/// records its body and reports the chime silenced (the aplay backend's
/// answer: `ducked: true`, the chime stopped rather than attenuated).
async fn spawn_aplay_chime_satellite() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let ducks = Arc::new(Mutex::new(Vec::new()));
    let recorded = ducks.clone();
    let app = Router::new()
        .route(
            "/chime/start",
            post(|| async {
                std::future::pending::<()>().await;
                Json(json!({}))
            }),
        )
        .route(
            "/chime/duck",
            post(move |Json(body): Json<Value>| {
                let recorded = recorded.clone();
                async move {
                    recorded.lock().unwrap().push(body);
                    Json(json!({ "ducked": true, "delta_db": 20.0 }))
                }
            }),
        );
    (spawn_server(app).await, ducks)
}

// spec: audio-duck-on-wake/wake-detection-during-a-firing-chime-silences-the-chime-aplay-backend
#[tokio::test]
async fn wake_during_aplay_chime_ducks_chime_and_returns_chime_ducked() {
    let _guard = env_guard();
    let (satellite, ducks) = spawn_aplay_chime_satellite().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    state.chime.fire();
    let started = std::time::Instant::now();
    while !state.chime.is_active() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "chime never went active"
        );
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }

    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(Body::empty())
                .expect("listening/start request"),
        )
        .await
        .expect("listening/start response");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body"),
    )
    .expect("json body");

    assert_eq!(
        ducks.lock().unwrap().as_slice(),
        [json!({ "delta_db": 20 })],
        "the orchestrator instructs the satellite to attenuate the chime once"
    );
    assert_eq!(body["result"]["paused"], json!(false));
    assert_eq!(body["result"]["chime_ducked"], json!(true));
}
