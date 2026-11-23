//! Spoken response — `tts.speak` outcomes against a stubbed Piper `/speak`:
//! success carries the synthesis fields, an unreachable service is a typed
//! `tts_unreachable` error, and a reachable-but-slow service is a typed
//! `tts_timeout` error naming its budget, whether it stalls before the
//! response or partway through the body.

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::tts::TtsClient;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn tts_config(tts_url: String, tts_timeout_secs: u64) -> Config {
    Config {
        tts_url,
        tts_enabled: true,
        tts_timeout_secs,
        ..Config::test_default()
    }
}

/// A Piper stub that accepts the connection, flushes response headers
/// promising a body, then never writes it.
async fn spawn_body_stalling_tts() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 64\r\n\r\n",
                    )
                    .await;
                let _ = socket.flush().await;
                std::future::pending::<()>().await;
            });
        }
    });
    format!("http://{}", addr)
}

/// A Piper stub whose `/speak` succeeds, so the caller can show it is still
/// able to speak after an error (the process kept running).
async fn spawn_working_tts() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "duration_ms": 1234,
            "audio_out": "default",
            "voice": "en_GB-alba-medium",
            "chars": 15
        })))
        .mount(&server)
        .await;
    server
}

// spec: spoken-response/text-is-spoken-successfully
#[tokio::test]
async fn speak_success_returns_duration_voice_audio_out_and_chars() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .and(body_partial_json(json!({ "text": "Playing Radio 4" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "duration_ms": 1234,
            "audio_out": "default",
            "voice": "en_GB-alba-medium",
            "chars": 15
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = TtsClient::new(&tts_config(server.uri(), 5));
    let spoken = client
        .speak("Playing Radio 4")
        .await
        .expect("a reachable TTS service with audio returns success");

    assert!(spoken.success);
    assert_eq!(spoken.duration_ms, 1234);
    assert_eq!(spoken.voice, "en_GB-alba-medium");
    assert_eq!(spoken.audio_out, "default");
    assert_eq!(spoken.chars, 15);
    // The text was handed to the service to synthesise and play (`expect(1)`
    // on the body-matched mock is verified when the server drops).
}

// spec: spoken-response/tts-service-is-unreachable
#[tokio::test]
async fn speak_unreachable_returns_tts_unreachable_and_caller_keeps_running() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let client = TtsClient::new(&tts_config(format!("http://{}", addr), 5));
    let err = client
        .speak("Sorry, I cannot reach Radio 4")
        .await
        .expect_err("nothing listens at RADIOBOX_TTS_URL");
    assert_eq!(err.kind(), "tts_unreachable");

    // The error is a value, not a panic or exit: the same process carries on
    // and speaks through a working service.
    let working = spawn_working_tts().await;
    let after = TtsClient::new(&tts_config(working.uri(), 5));
    assert!(after.speak("still here").await.is_ok());
}

// spec: spoken-response/tts-service-is-reachable-but-does-not-answer-in-time
#[tokio::test]
async fn speak_stall_before_response_returns_tts_timeout_naming_budget() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(3)))
        .mount(&server)
        .await;

    let client = TtsClient::new(&tts_config(server.uri(), 1));
    let err = client
        .speak("a long spoken answer")
        .await
        .expect_err("synthesis and playback exceed the 1 s budget");

    assert_eq!(err.kind(), "tts_timeout");
    assert_ne!(err.kind(), "tts_unreachable");
    let message = err.to_string();
    assert!(message.contains("timed out after 1s"), "budget named: {message}");
    assert!(!message.contains("unreachable"), "not called unreachable: {message}");

    let working = spawn_working_tts().await;
    let after = TtsClient::new(&tts_config(working.uri(), 5));
    assert!(after.speak("still here").await.is_ok());
}

// spec: spoken-response/tts-service-is-reachable-but-does-not-answer-in-time
#[tokio::test]
async fn speak_stall_mid_body_returns_tts_timeout_naming_budget() {
    let uri = spawn_body_stalling_tts().await;
    let client = TtsClient::new(&tts_config(uri, 1));
    let err = client
        .speak("a long spoken answer")
        .await
        .expect_err("the body never finishes within the 1 s budget");

    assert_eq!(err.kind(), "tts_timeout");
    let message = err.to_string();
    assert!(message.contains("timed out after 1s"), "budget named: {message}");
    assert!(!message.contains("unreachable"), "not called unreachable: {message}");

    let working = spawn_working_tts().await;
    let after = TtsClient::new(&tts_config(working.uri(), 5));
    assert!(after.speak("still here").await.is_ok());
}
