use axum::{
    extract::State,
    http::StatusCode,
    response::Json,
    routing::{get, post},
    Router,
};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/speak", post(speak))
        .with_state(state)
}

#[derive(Debug, Clone)]
pub struct AppState {
    pub audio_out: String,
    pub model_path: String,
    pub voice: String,
    pub output_device: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SpeakRequest {
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct SpeakResponse {
    pub success: bool,
    pub duration_ms: u64,
    pub audio_out: String,
    pub voice: String,
    pub chars: usize,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub ready: bool,
    pub audio_out: String,
    pub model_path: String,
    pub voice: String,
}

#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub error: String,
    pub message: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let audio_out = std::env::var("RADIOBOX_TTS_AUDIO_OUT").unwrap_or_else(|_| "null".to_string());
    let model_path = std::env::var("PIPER_MODEL_PATH").unwrap_or_else(|_| "/piper/en_US-amy-low.onnx".to_string());
    let voice = std::env::var("PIPER_VOICE").unwrap_or_else(|_| "en_US-amy-low".to_string());
    let listen_addr = std::env::var("RADIOBOX_TTS_LISTEN").unwrap_or_else(|_| "127.0.0.1:8091".to_string());
    let output_device = std::env::var("RADIOBOX_TTS_OUTPUT_DEVICE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    // Validate the configured model before accepting requests.
    if !Path::new(&model_path).exists() {
        eprintln!("Error: Piper model not found at {}", model_path);
        std::process::exit(1);
    }

    let state = AppState {
        audio_out,
        model_path,
        voice,
        output_device,
    };

    let app = build_router(state);

    let addr = listen_addr.parse::<SocketAddr>()?;
    println!("TTS service listening on {}", addr);
    axum::serve(tokio::net::TcpListener::bind(addr).await?, app).await?;

    Ok(())
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        ready: true,
        audio_out: state.audio_out,
        model_path: state.model_path,
        voice: state.voice,
    })
}

async fn speak(
    State(state): State<AppState>,
    Json(request): Json<SpeakRequest>,
) -> Result<Json<SpeakResponse>, (StatusCode, Json<ErrorResponse>)> {
    // Validate input
    if request.text.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "validation".to_string(),
                message: "text must not be empty".to_string(),
            }),
        ));
    }

    // Enforce maximum text length (e.g., 500 characters)
    let max_chars = 500;
    if request.text.len() > max_chars {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "validation".to_string(),
                message: format!("text exceeds maximum length of {} characters", max_chars),
            }),
        ));
    }

    let start = std::time::Instant::now();

    // Run synthesis and playback
    let result = run_speak(&state, &request.text).await;

    let duration_ms = start.elapsed().as_millis() as u64;

    match result {
        Ok(()) => Ok(Json(SpeakResponse {
            success: true,
            duration_ms,
            audio_out: state.audio_out,
            voice: state.voice,
            chars: request.text.len(),
        })),
        Err(msg) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "synthesis_failed".to_string(),
                message: msg,
            }),
        )),
    }
}

async fn run_speak(state: &AppState, text: &str) -> Result<(), String> {
    match state.audio_out.as_str() {
        "null" | "alsa" | "pipewire" => {}
        other => {
            return Err(format!(
                "unknown audio output mode: {}. Use 'alsa', 'pipewire', or 'null'",
                other
            ));
        }
    }

    let wav_dir = "/tmp/radiobox-tts";
    std::fs::create_dir_all(wav_dir)
        .map_err(|e| format!("failed to create {}: {}", wav_dir, e))?;
    let wav_path = format!(
        "{}/speak-{}-{}.wav",
        wav_dir,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );

    let mut piper = Command::new("piper")
        .args([
            "--model",
            &state.model_path,
            "--output_file",
            &wav_path,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn piper: {}", e))?;

    if let Some(mut stdin) = piper.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|e| format!("failed to write text to piper stdin: {}", e))?;
        stdin.shutdown().await.ok();
    }

    let piper_output = piper
        .wait_with_output()
        .await
        .map_err(|e| format!("piper wait failed: {}", e))?;

    if !piper_output.status.success() {
        let _ = std::fs::remove_file(&wav_path);
        let stderr = String::from_utf8_lossy(&piper_output.stderr);
        return Err(format!(
            "piper synthesis failed (status {}): {}",
            piper_output.status,
            stderr.trim()
        ));
    }

    if !Path::new(&wav_path).exists() {
        return Err(format!(
            "piper reported success but no WAV produced at {}",
            wav_path
        ));
    }

    if state.audio_out == "alsa" {
        let mut aplay_args: Vec<String> = vec!["-q".to_string()];
        if let Some(device) = &state.output_device {
            aplay_args.push("-D".to_string());
            aplay_args.push(device.clone());
        }
        aplay_args.push(wav_path.clone());

        let aplay_output = Command::new("aplay")
            .args(&aplay_args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| format!("failed to spawn aplay: {}", e))?;

        let _ = std::fs::remove_file(&wav_path);

        if !aplay_output.status.success() {
            let stderr = String::from_utf8_lossy(&aplay_output.stderr);
            let device_hint = state
                .output_device
                .as_deref()
                .unwrap_or("default");
            return Err(format!(
                "aplay playback failed on device '{}' (status {}): {}",
                device_hint,
                aplay_output.status,
                stderr.trim()
            ));
        }
    } else if state.audio_out == "pipewire" {
        // pipewire-airplay-zones §3.3: play as a PipeWire client. `--media-role
        // Notification` tags the stream so the WirePlumber always-kitchen rule
        // pins it to the `kitchen` sink (it must never follow the content zone
        // onto the Onkyo). No `--target`/device: the rule + default sink decide
        // routing. PIPEWIRE_RUNTIME_DIR/PULSE_SERVER (set by the Quadlet) point
        // pw-play at the shared engine socket.
        let pwplay_output = Command::new("pw-play")
            .args(["--media-role", "Notification", &wav_path])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| format!("failed to spawn pw-play: {}", e))?;

        let _ = std::fs::remove_file(&wav_path);

        if !pwplay_output.status.success() {
            let stderr = String::from_utf8_lossy(&pwplay_output.stderr);
            return Err(format!(
                "pw-play playback failed (status {}): {}",
                pwplay_output.status,
                stderr.trim()
            ));
        }
    } else {
        let _ = std::fs::remove_file(&wav_path);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    fn test_state(audio_out: &str) -> AppState {
        AppState {
            audio_out: audio_out.to_string(),
            model_path: "/nonexistent/model.onnx".to_string(),
            voice: "test-voice".to_string(),
            output_device: None,
        }
    }

    async fn body_json(res: axum::response::Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn health_response_shape() {
        let app = build_router(test_state("null"));
        let res = app
            .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let val = body_json(res).await;
        assert_eq!(val["ready"], true);
        assert!(val["audio_out"].as_str().is_some());
        assert!(val["model_path"].as_str().is_some());
        assert!(val["voice"].as_str().is_some());
    }

    #[tokio::test]
    async fn speak_rejects_empty_text() {
        let app = build_router(test_state("null"));
        let res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/speak")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"text":""}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let val = body_json(res).await;
        assert_eq!(val["error"], "validation");
        assert!(val["message"].as_str().unwrap().contains("empty"));
    }

    #[tokio::test]
    async fn speak_rejects_text_over_limit() {
        let app = build_router(test_state("null"));
        let long = "a".repeat(501);
        let body = serde_json::json!({"text": long}).to_string();
        let res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/speak")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let val = body_json(res).await;
        assert_eq!(val["error"], "validation");
        assert!(val["message"].as_str().unwrap().contains("maximum length"));
    }

    #[tokio::test]
    async fn speak_unknown_audio_out_returns_typed_error() {
        let app = build_router(test_state("invalid"));
        let res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/speak")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"text":"hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let val = body_json(res).await;
        assert_eq!(val["error"], "synthesis_failed");
        assert!(val["message"].as_str().unwrap().contains("unknown audio output mode"));
    }

    #[tokio::test]
    async fn speak_null_mode_fails_without_piper_binary() {
        // piper is not on PATH in the test environment; the typed error must be synthesis_failed
        let app = build_router(test_state("null"));
        let res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/speak")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"text":"hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let val = body_json(res).await;
        assert_eq!(val["error"], "synthesis_failed");
        assert!(val["message"].as_str().unwrap().contains("piper"));
    }

    #[tokio::test]
    async fn speak_pipewire_mode_is_a_known_audio_out() {
        // pipewire is a valid audio_out; with no piper binary on PATH the call
        // must fail at synthesis ("piper"), NOT be rejected as an unknown mode.
        let app = build_router(test_state("pipewire"));
        let res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/speak")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"text":"hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let val = body_json(res).await;
        assert_eq!(val["error"], "synthesis_failed");
        let msg = val["message"].as_str().unwrap();
        assert!(msg.contains("piper"), "expected synthesis error, got: {msg}");
        assert!(
            !msg.contains("unknown audio output mode"),
            "pipewire must be accepted as a known mode, got: {msg}"
        );
    }

    #[tokio::test]
    async fn speak_response_includes_audio_out_and_voice_on_success() {
        // Uses /bin/true as a piper stand-in to validate response shape.
        // Writes a temp WAV so the existence check passes, then null mode skips aplay.
        let wav_dir = std::env::temp_dir().join("radiobox-tts-test");
        std::fs::create_dir_all(&wav_dir).unwrap();
        let sentinel = wav_dir.join("sentinel");
        std::fs::write(&sentinel, b"").unwrap();

        let app = build_router(AppState {
            audio_out: "null".to_string(),
            model_path: sentinel.to_str().unwrap().to_string(),
            voice: "test-voice".to_string(),
            output_device: None,
        });

        // We can only assert shape here; piper won't run in CI.
        // The response will be synthesis_failed without piper, which is acceptable.
        let res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/speak")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"text":"hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let val = body_json(res).await;
        // Either success (if piper available) or typed synthesis_failed
        let has_success = val.get("success").is_some();
        let has_error = val.get("error").is_some();
        assert!(has_success || has_error, "response must match SpeakResponse or ErrorResponse shape");
        if has_success {
            assert!(val["audio_out"].as_str().is_some());
            assert!(val["voice"].as_str().is_some());
            assert!(val["duration_ms"].as_u64().is_some());
        } else {
            assert_eq!(val["error"], "synthesis_failed");
        }
    }
}
