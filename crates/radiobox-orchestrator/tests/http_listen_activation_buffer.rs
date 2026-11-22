//! activations-buffer §3.4 — drive `/listen` end-to-end with capture
//! enabled and verify both files land with the expected JSON payload.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

#[tokio::test]
async fn listen_writes_activation_record_for_successful_turn() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 60, "heard_text": "set a one minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);

    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-activation-bound",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    // Fire-and-forget: spin briefly until the writer's spawned task lands.
    let mut found_stem: Option<String> = None;
    for _ in 0..100 {
        let mut stems = std::collections::BTreeSet::new();
        let mut rd = tokio::fs::read_dir(tmp.path()).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".tmp") {
                continue;
            }
            if let Some((stem, _)) = name.rsplit_once('.') {
                stems.insert(stem.to_string());
            }
        }
        if let Some(s) = stems.into_iter().next() {
            found_stem = Some(s);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let stem = found_stem.expect("activation stem written");

    assert!(tmp.path().join(format!("{stem}.wav")).exists());
    let json_path = tmp.path().join(format!("{stem}.json"));
    let json_bytes = tokio::fs::read(&json_path).await.expect("read json");
    let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");
    assert_eq!(parsed["schema"], json!("radiobox.activation/v1"));
    // ASR disabled in tests → empty text → router falls through to
    // LlmFallthroughSkill which drives Gemma. The Ollama stub returns
    // start_timer, so the dispatch routes through `timer::dispatch_timer`
    // which sets `attributed_skill = "timer"`. intent.via = "llm" since
    // Gemma picked it (vs. a closed-vocab regex match).
    assert_eq!(parsed["intent"]["skill"], json!("timer"));
    assert_eq!(parsed["intent"]["via"], json!("llm"));
    assert_eq!(parsed["intent"]["command"], json!("start_timer"));
    assert_eq!(parsed["intent"]["args"]["duration_secs"], json!(60));
    assert_eq!(parsed["outcome"], json!("success"));
}

// spec: activations-buffer/validation-failure-record-carries-outcome-error-and-no-intent
#[tokio::test]
async fn validation_failure_record_has_null_skill_and_error_outcome() {
    let _guard = env_guard();
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;
    let app = router(ServerState::new(cfg).expect("server state"));

    // Multipart body with a `source` field but no WAV `file` part.
    let boundary = "radiobox-validation-bound";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nwakeword\r\n--{boundary}--\r\n"
    );
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body))
        .unwrap();
    let response = app.oneshot(request).await.expect("listen response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut parsed: Option<Value> = None;
    for _ in 0..100 {
        let mut rd = tokio::fs::read_dir(tmp.path()).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                parsed = Some(serde_json::from_slice(&bytes).expect("parse json"));
            }
        }
        if parsed.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let parsed = parsed.expect("validation-failure activation record written");
    assert_eq!(parsed["outcome"], json!("error"));
    assert!(parsed["error"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(parsed["intent"]["command"].is_null());
    assert!(parsed["intent"]["args"].is_null());
    assert_eq!(parsed["intent"]["via"], json!("none"));
    assert!(
        parsed["intent"].get("skill").is_some_and(Value::is_null),
        "intent.skill must be null, got {:?}",
        parsed["intent"].get("skill")
    );
}
