//! Boot-wiring test for the multi-timer fire pipeline.
//!
//! The chime unit tests drive `ChimeCoordinator::fire_timer` and
//! `set_announcer` directly on a bare coordinator, so **they all stay green
//! if `run_server`'s fire loop goes back to the anonymous `chime.fire()` or
//! the `set_announcer(dispatch_confirmation)` block is deleted** — and then
//! coexisting timers would never announce on the Pi (the live two-timer
//! bug). This test boots the real `run_server`, lets two past-due
//! coexisting timers fire from the persisted state file, and asserts each
//! chime is followed by its own spoken announcement on the Piper stub.
//!
//! Own binary on purpose: it mutates process-wide env (`OLLAMA_BASE_URL`).

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::timer::Timer;
use serde_json::{json, Value};

/// Claim a free port, then release it so `run_server` can bind it.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe listener");
    let port = listener.local_addr().expect("probe listener addr").port();
    drop(listener);
    port
}

fn past_due(minutes: u64) -> Timer {
    Timer {
        id: uuid::Uuid::new_v4(),
        label: None,
        duration: Duration::from_secs(minutes * 60),
        started_at: chrono::Utc::now() - chrono::Duration::minutes(30),
        paused_at: None,
        coexisted: true,
    }
}

// spec: voice-timers/timer-fires-on-reload-if-target-time-passed-during-restart
#[tokio::test(flavor = "multi_thread")]
async fn run_server_rings_and_announces_each_coexisting_timer() {
    // Ordered log shared by the satellite (chime) and Piper (speech) stubs.
    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let chime_log = log.clone();
    let satellite = spawn_server(
        Router::new()
            .route(
                "/chime/start",
                post(move |Json(_): Json<Value>| {
                    let log = chime_log.clone();
                    async move {
                        log.lock().unwrap().push("chime".to_string());
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        Json(json!({ "completed": true, "interrupted": false, "played_ms": 50 }))
                    }
                }),
            )
            .route("/cancel-ack", post(|| async { StatusCode::ACCEPTED })),
    )
    .await;

    let speak_log = log.clone();
    let piper = spawn_server(Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let log = speak_log.clone();
            async move {
                let text = body["text"].as_str().unwrap_or_default().to_string();
                log.lock().unwrap().push(format!("speak:{text}"));
                Json(json!({
                    "success": true,
                    "duration_ms": 10,
                    "audio_out": "default",
                    "voice": "en_GB-northern_english_male-medium",
                    "chars": text.len(),
                }))
            }
        }),
    ))
    .await;

    // Keep the boot warm-up off any real Ollama.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.subsystems.ranker_probe_initial_delay = Duration::from_secs(600);
    cfg.subsystems.ranker_probe_interval = Duration::from_secs(600);
    cfg.http_listen = format!("127.0.0.1:{}", free_port());
    std::fs::write(
        &cfg.timer_state_path,
        serde_json::to_vec(&json!({
            "version": 2,
            "timers": [past_due(1), past_due(2)],
        }))
        .unwrap(),
    )
    .expect("seed timer state");
    let state_path = cfg.timer_state_path.clone();

    let server = tokio::spawn(radiobox_orchestrator::server::run_server(cfg));

    let deadline = Instant::now() + Duration::from_secs(10);
    let events = loop {
        let events = log.lock().unwrap().clone();
        if events.iter().filter(|e| e.starts_with("speak:")).count() >= 2 {
            break events;
        }
        assert!(
            Instant::now() < deadline,
            "both coexisting timers must ring and announce via run_server's \
             fire loop + dispatch_confirmation announcer; saw {events:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    assert_eq!(events.len(), 4, "{events:?}");
    assert_eq!(events[0], "chime", "{events:?}");
    assert!(events[1].starts_with("speak:"), "{events:?}");
    assert_eq!(events[2], "chime", "{events:?}");
    assert!(events[3].starts_with("speak:"), "{events:?}");
    let mut spoken = vec![events[1].clone(), events[3].clone()];
    spoken.sort();
    assert_eq!(
        spoken,
        [
            "speak:Your 1-minute timer is done.",
            "speak:Your 2-minute timer is done.",
        ]
    );

    server.abort();
    let _ = std::fs::remove_file(state_path);
}
