//! `/listen` with Ollama unreachable AND the TTS service unreachable: the
//! primary `ollama_unreachable` error survives and the failed error-speech
//! attempt is reported as an additive `result.tts` diagnostic.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use tower::util::ServiceExt;

// spec: spoken-response/command-fails-and-error-speech-also-fails
#[tokio::test]
async fn listen_ollama_unreachable_keeps_primary_error_when_error_speech_also_fails() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = "http://127.0.0.1:1".to_string();

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-error-speech-fails",
            "RIFFfakeWAVE",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body bytes");
    let json: Value = serde_json::from_slice(&body).expect("listen JSON");

    // THEN the HTTP response remains the original ollama_unreachable error.
    assert_eq!(json["ok"], Value::Bool(false));
    assert_eq!(json["error"]["kind"], "ollama_unreachable", "body: {json}");

    // AND it carries a TTS diagnostic for the failed error speech.
    let tts = &json["result"]["tts"];
    assert_eq!(tts["attempted"], Value::Bool(true), "body: {json}");
    assert_eq!(tts["success"], Value::Bool(false), "body: {json}");
    assert!(
        tts["error"]["kind"].is_string(),
        "failed TTS diagnostic should name its error kind, body: {json}"
    );
}
