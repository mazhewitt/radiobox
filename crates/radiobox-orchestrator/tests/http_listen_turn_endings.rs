//! Driver-level coverage for the `/listen` turn endings' trailing
//! bookkeeping (architecture-debt-survey/05, seam 4): the activation
//! `outcome` each ending records, and that a coalesced re-ask does NOT end
//! the listen window. The pure `turn_ending` table is unit-tested in
//! `http::listen::turn_decision_tests`; these catch wiring slips in the
//! async handler (a site passing the wrong `TurnEndingKind`).

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::config::AsrFallback;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

fn activation_config(dir: &std::path::Path) -> radiobox_orchestrator::config::Config {
    let mut cfg = test_config();
    cfg.activations_enabled = true;
    cfg.activations_dir = dir.to_path_buf();
    cfg
}

async fn await_activation_json(dir: &std::path::Path) -> Value {
    for _ in 0..100 {
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                return serde_json::from_slice(&bytes).expect("parse json");
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("activation record never written");
}

fn restore_env(key: &str, previous: Option<String>) {
    match previous {
        Some(v) => std::env::set_var(key, v),
        None => std::env::remove_var(key),
    }
}

#[tokio::test]
async fn no_route_turn_records_a_refused_activation() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let app = router(ServerState::new(activation_config(tmp.path())).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-ending-noroute",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            Some("0.1"),
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let record = await_activation_json(tmp.path()).await;
    assert_eq!(record["outcome"], json!("refused"), "{record}");
    restore_env("OLLAMA_BASE_URL", previous);
}

#[tokio::test]
async fn real_routed_error_records_an_error_activation() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let app = router(ServerState::new(activation_config(tmp.path())).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-ending-error",
            "RIFFfakeWAVE-payload",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

    let record = await_activation_json(tmp.path()).await;
    assert_eq!(record["outcome"], json!("error"), "{record}");
    restore_env("OLLAMA_BASE_URL", previous);
}

#[tokio::test]
async fn asr_unavailable_records_an_error_activation() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = activation_config(tmp.path());
    cfg.asr_fallback = AsrFallback::Error;
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-ending-asr",
            "RIFFfakeWAVE-payload",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert!(response.status().is_server_error(), "{}", response.status());

    let record = await_activation_json(tmp.path()).await;
    assert_eq!(record["outcome"], json!("error"), "{record}");
    assert_eq!(record["error"], json!("asr unavailable"), "{record}");
    restore_env("OLLAMA_BASE_URL", previous);
}

/// A `/listen` carrying an `epoch` field (the multipart helper has none).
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

/// A re-ask of a turn that is still resolving coalesces into it and must
/// NOT end the listen window: the in-flight turn owns the live answer, so
/// completing here would resume ducked audio under it.
#[tokio::test]
async fn coalesced_reask_does_not_end_the_listen_window() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    // Never reached on the coalesce path; unreachable so a slip that routes
    // instead fails loudly rather than hanging.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (resolver, requests) = spawn_unpause_tracking_resolver().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    // Ducked BBC under an open listen window…
    state
        .conversation
        .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
        .await;
    let _token = state.conversation.start(&state).await;
    // …and an in-flight turn (epoch 1) still resolving the same utterance
    // the ASR fall-through will produce for this capture.
    state
        .conversation
        .begin_resolving("audio transcription unavailable", 1)
        .await;

    let app = router(state.clone());
    let response = app
        .oneshot(epoch_listen_request("radiobox-ending-coalesce", 2))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["result"], json!({"coalesced": true}), "{json}");

    // The window was not completed: no resume reached the resolver.
    assert!(
        requests.lock().expect("lock").is_empty(),
        "coalesced turn must not complete the listen window"
    );

    // Control: the observable is live — completing the window DOES resume.
    state.conversation.complete(&state, None).await;
    assert_eq!(requests.lock().expect("lock").as_slice(), ["unpause"]);
    restore_env("OLLAMA_BASE_URL", previous);
}

/// A coalesced re-ask is exactly the turn where someone had to repeat
/// themselves, so its record must carry the request audio like any other.
// spec: activations-buffer/enabled-host-writes-a-record-per-listen
#[tokio::test]
async fn coalesced_reask_writes_an_activation_record_with_audio() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (resolver, _requests) = spawn_unpause_tracking_resolver().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = activation_config(tmp.path());
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
        .await;
    let _token = state.conversation.start(&state).await;
    state
        .conversation
        .begin_resolving("audio transcription unavailable", 1)
        .await;

    let response = router(state.clone())
        .oneshot(epoch_listen_request("radiobox-ending-coalesce-rec", 2))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let record = await_activation_json(tmp.path()).await;
    assert_eq!(record["outcome"], json!("success"), "{record}");
    let mut stems = Vec::new();
    let mut rd = tokio::fs::read_dir(tmp.path()).await.expect("readdir");
    while let Some(e) = rd.next_entry().await.expect("entry") {
        let name = e.file_name().into_string().unwrap();
        if let Some(stem) = name.strip_suffix(".json") {
            stems.push(stem.to_string());
        }
    }
    assert_eq!(stems.len(), 1, "exactly one stem: {stems:?}");
    let wav = tokio::fs::read(tmp.path().join(format!("{}.wav", stems[0])))
        .await
        .expect("coalesced record has its .wav");
    assert_eq!(wav, b"RIFFfakeWAVE");
    restore_env("OLLAMA_BASE_URL", previous);
}
