//! Listen-level coverage for the wake-word loop's turn supersede/coalesce
//! rules: a re-ask of a still-resolving turn coalesces into it (one answer
//! reaches the speaker), while a different utterance supersedes it (the old
//! answer is gated out under its older epoch).

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::confirmation::dispatch_confirmation;
use radiobox_orchestrator::conversation::{
    current_turn_epoch, set_turn_epoch, with_turn_epoch, TurnOutcome,
};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tower::util::ServiceExt;

/// Satellite stub that records the full `/play-canned` request URI (path AND
/// query), so a test can read the `?epoch=` stamp the satellite gate keys on.
async fn spawn_uri_recording_satellite() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let uris = Arc::new(Mutex::new(Vec::new()));
    let tracked = uris.clone();
    let app = axum::Router::new()
        .route(
            "/play-canned/:id",
            axum::routing::post(move |uri: axum::http::Uri| {
                let tracked = tracked.clone();
                async move {
                    tracked.lock().expect("uri lock").push(uri.to_string());
                    (StatusCode::ACCEPTED, axum::Json(json!({"dispatched": true})))
                }
            }),
        )
        .route("/cancel-ack", axum::routing::post(|| async { StatusCode::ACCEPTED }));
    (spawn_server(app).await, uris)
}

/// The `epoch` query value of a recorded `/play-canned` URI.
fn stamped_epoch(uri: &str) -> Option<u64> {
    let query = uri.split_once('?')?.1;
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("epoch="))
        .and_then(|v| v.parse().ok())
}

/// The utterance the ASR fall-through yields for this test's fake capture
/// (the ASR URL is unreachable in `test_config`).
const FALLTHROUGH_UTTERANCE: &str = "audio transcription unavailable";

fn restore_env(key: &str, previous: Option<String>) {
    match previous {
        Some(v) => std::env::set_var(key, v),
        None => std::env::remove_var(key),
    }
}

/// A wakeword `/listen` carrying an `epoch` field.
fn epoch_listen_request(boundary: &str, epoch: u64) -> Request<Body> {
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nwakeword\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"epoch\"\r\n\r\n{epoch}\r\n\
         --{boundary}--\r\n"
    );
    Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .expect("listen request")
}

async fn post_json(state: &Arc<ServerState>, req: Request<Body>) -> Value {
    let response = router(state.clone()).oneshot(req).await.expect("listen response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let mut json: Value = serde_json::from_slice(&body).expect("json");
    json["_status"] = json!(status.as_u16());
    json
}

/// Advance the live epoch until it is at least `floor`, so each test keys the
/// process-global coalesce promotion map with its own epochs.
async fn advance_epoch_to(state: &Arc<ServerState>, floor: u64) {
    while state.conversation.epoch().await < floor {
        state.conversation.begin_turn().await;
    }
}

// spec: wake-word-loop/re-ask-of-an-in-flight-turn-coalesces-instead-of-cancelling
#[tokio::test]
async fn reask_of_resolving_turn_coalesces_and_only_its_answer_reaches_the_speaker() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (satellite, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = Arc::new(
        ServerState::new(config_with_tts_satellite(&piper.base_url, &satellite.base_url))
            .expect("server state"),
    );
    advance_epoch_to(&state, 10).await;

    // WHEN a turn is still resolving (no result yet)…
    let in_flight = state.conversation.begin_turn().await;
    state
        .conversation
        .begin_resolving(FALLTHROUGH_UTTERANCE, in_flight)
        .await;
    // …AND a new capture (newer wake) arrives with the same utterance.
    let reask = state.conversation.begin_turn().await;
    assert!(reask > in_flight);
    let json = post_json(&state, epoch_listen_request("wwl-coalesce", reask)).await;

    // THEN it coalesces with the in-flight turn…
    assert_eq!(json["_status"], json!(StatusCode::OK.as_u16()), "{json}");
    assert_eq!(json["result"], json!({"coalesced": true}), "{json}");
    // …and the coalesced capture itself produced no response.
    assert!(sat_calls.lock().unwrap().play_canned.is_empty());
    assert_eq!(*piper_count.lock().unwrap(), 0);

    // AND the still-computing answer is not killed: it now finishes under its
    // own (older) epoch and is promoted past the newer wake, so it speaks.
    let (effective, diag) = with_turn_epoch(async {
        set_turn_epoch(in_flight);
        let effective = current_turn_epoch();
        let diag = dispatch_confirmation(&state, "Here is the answer you asked for twice.").await;
        (effective, diag)
    })
    .await;
    assert_eq!(effective, reask, "in-flight answer promoted to the re-ask epoch");
    let diag = diag.expect("diagnostic");
    assert_ne!(diag.voice.as_deref(), Some("skipped_superseded"), "{diag:?}");
    state
        .conversation
        .mark_turn_outcome(in_flight, TurnOutcome::Resolved)
        .await;

    // AND exactly one response for that utterance reached the speaker.
    let spoken = sat_calls.lock().unwrap().play_canned.len() + *piper_count.lock().unwrap();
    assert_eq!(spoken, 1, "exactly one response reaches the speaker");
    restore_env("OLLAMA_BASE_URL", previous);
}

// spec: wake-word-loop/a-different-utterance-still-supersedes
#[tokio::test]
async fn different_utterance_supersedes_and_prior_answer_is_gated_out() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (satellite, canned_uris) = spawn_uri_recording_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = Arc::new(
        ServerState::new(config_with_tts_satellite(&piper.base_url, &satellite.base_url))
            .expect("server state"),
    );
    advance_epoch_to(&state, 30).await;

    // WHEN a turn is in flight…
    let old = state.conversation.begin_turn().await;
    state.conversation.begin_resolving("play radio four", old).await;
    // …AND a new wake arrives with a different utterance.
    let new = state.conversation.begin_turn().await;
    let json = post_json(&state, epoch_listen_request("wwl-supersede", new)).await;

    // THEN the new turn is a fresh turn (not coalesced) with a greater epoch.
    assert_ne!(json["result"], json!({"coalesced": true}), "{json}");
    assert!(new > old, "superseding turn carries a greater epoch");
    assert_eq!(state.conversation.epoch().await, new);

    // AND the prior turn's response is gated out per the satellite epoch-gate
    // requirement. Its canned answer reaches the satellite stamped with the
    // OLD epoch (no coalesce promotion), which is older than the satellite's
    // active epoch, so the satellite drops it (that drop is proven by
    // satellite/tests/test_wakeword_play_canned.py::test_stale_epoch_dropped).
    canned_uris.lock().unwrap().clear();
    let (effective, canned_diag) = with_turn_epoch(async {
        set_turn_epoch(old);
        let effective = current_turn_epoch();
        let diag = dispatch_confirmation(&state, "Playing BBC Radio 4").await;
        (effective, diag)
    })
    .await;
    assert_eq!(effective, old, "superseded answer keeps its older epoch");
    let canned_diag = canned_diag.expect("canned diagnostic");
    assert_eq!(canned_diag.voice.as_deref(), Some("canned"), "{canned_diag:?}");
    let uris = canned_uris.lock().unwrap().clone();
    assert_eq!(uris.len(), 1, "{uris:?}");
    assert!(uris[0].starts_with("/play-canned/playing_radio_4"), "{uris:?}");
    let stamp = stamped_epoch(&uris[0]).expect("canned playback carries an epoch stamp");
    assert_eq!(stamp, old, "stamped with the superseded turn's epoch");
    assert!(stamp < state.conversation.epoch().await, "stamp is stale vs the live epoch");

    // Piper prose has no satellite hop, so its half of the gate is enforced
    // orchestrator-side: the superseded turn's prose is skipped, not spoken.
    let piper_before = *piper_count.lock().unwrap();
    let prose_diag = with_turn_epoch(async {
        set_turn_epoch(old);
        dispatch_confirmation(&state, "Here is the stale answer to the old question.").await
    })
    .await
    .expect("prose diagnostic");
    assert_eq!(prose_diag.voice.as_deref(), Some("skipped_superseded"), "{prose_diag:?}");
    assert_eq!(*piper_count.lock().unwrap(), piper_before);
    restore_env("OLLAMA_BASE_URL", previous);
}
