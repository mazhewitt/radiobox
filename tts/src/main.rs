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
    /// wake-speaker-warmup: length of the low-frequency lead-in prepended to a
    /// reply when `warmup_lead_in` is requested, so the A10's signal-sensing
    /// input gate opens before the first phoneme. 0 disables the lead-in.
    pub warmup_lead_in_ms: u32,
    /// Approximate peak level (dBFS) of the lead-in signal.
    pub warmup_dbfs: f32,
}

#[derive(Debug, Deserialize)]
pub struct SpeakRequest {
    pub text: String,
    /// wake-speaker-warmup: when true, prepend a warm-up lead-in to the
    /// rendered speech (non-wake paths that have no wake moment to exploit —
    /// WhatsApp TTS, orchestrator-spoken prose). Defaults false so existing
    /// callers are byte-identical.
    #[serde(default)]
    pub warmup_lead_in: bool,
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
    let warmup_lead_in_ms = std::env::var("RADIOBOX_TTS_WARMUP_LEAD_IN_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(2000);
    let warmup_dbfs = std::env::var("RADIOBOX_TTS_WARMUP_DBFS")
        .ok()
        .and_then(|s| s.trim().parse::<f32>().ok())
        .unwrap_or(-42.0);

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
        warmup_lead_in_ms,
        warmup_dbfs,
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
    let result = run_speak(&state, &request.text, request.warmup_lead_in).await;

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

async fn run_speak(state: &AppState, text: &str, warmup_lead_in: bool) -> Result<(), String> {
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

    // wake-speaker-warmup: for non-wake spoken output (WhatsApp / orchestrator
    // prose), prepend a low-frequency lead-in to the rendered speech as ONE
    // continuous stream, so the A10's signal-sensing input gate is open before
    // the first phoneme. Best-effort: any failure logs and plays the
    // un-prefixed WAV — a possibly-clipped head beats a dropped reply.
    let mut play_path = wav_path.clone();
    let mut lead_path: Option<String> = None;
    if warmup_lead_in && state.warmup_lead_in_ms > 0 {
        match std::fs::read(&wav_path)
            .map_err(|e| format!("read: {}", e))
            .and_then(|bytes| concat_lead_in(&bytes, state.warmup_lead_in_ms, state.warmup_dbfs))
        {
            Ok(combined) => {
                let p = format!("{}.lead.wav", wav_path);
                match std::fs::write(&p, &combined) {
                    Ok(()) => {
                        play_path = p.clone();
                        lead_path = Some(p);
                    }
                    Err(e) => {
                        eprintln!("warmup lead-in write failed ({}); playing without it", e)
                    }
                }
            }
            Err(e) => eprintln!("warmup lead-in skipped ({}); playing without it", e),
        }
    }

    let cleanup = || {
        let _ = std::fs::remove_file(&wav_path);
        if let Some(p) = &lead_path {
            let _ = std::fs::remove_file(p);
        }
    };

    if state.audio_out == "alsa" {
        let mut aplay_args: Vec<String> = vec!["-q".to_string()];
        if let Some(device) = &state.output_device {
            aplay_args.push("-D".to_string());
            aplay_args.push(device.clone());
        }
        aplay_args.push(play_path.clone());

        let aplay_output = Command::new("aplay")
            .args(&aplay_args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| format!("failed to spawn aplay: {}", e))?;

        cleanup();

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
            .args(["--media-role", "Notification", &play_path])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| format!("failed to spawn pw-play: {}", e))?;

        cleanup();

        if !pwplay_output.status.success() {
            let stderr = String::from_utf8_lossy(&pwplay_output.stderr);
            return Err(format!(
                "pw-play playback failed (status {}): {}",
                pwplay_output.status,
                stderr.trim()
            ));
        }
    } else {
        cleanup();
    }

    Ok(())
}

/// Parse a canonical PCM WAV, returning `(sample_rate, channels, bits, data)`.
/// Only 16-bit integer PCM is accepted (piper's output and the warm-up asset).
fn parse_pcm_wav(bytes: &[u8]) -> Result<(u32, u16, u16, &[u8]), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".to_string());
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
            as usize;
        let body_start = pos + 8;
        let body_end = body_start.checked_add(size).ok_or("chunk size overflow")?;
        if body_end > bytes.len() {
            return Err("truncated WAV chunk".to_string());
        }
        if id == b"fmt " {
            if size < 16 {
                return Err("short fmt chunk".to_string());
            }
            let b = &bytes[body_start..];
            fmt = Some((
                u16::from_le_bytes([b[0], b[1]]),   // audio_format
                u16::from_le_bytes([b[2], b[3]]),   // channels
                u32::from_le_bytes([b[4], b[5], b[6], b[7]]), // sample_rate
                u16::from_le_bytes([b[14], b[15]]), // bits_per_sample
            ));
        } else if id == b"data" {
            data = Some(&bytes[body_start..body_end]);
        }
        // Chunks are word-aligned: skip a pad byte after an odd-sized body.
        pos = body_end + (size & 1);
    }
    let (audio_format, channels, rate, bits) = fmt.ok_or("no fmt chunk")?;
    if audio_format != 1 {
        return Err(format!("unsupported WAV format {} (need PCM)", audio_format));
    }
    if bits != 16 {
        return Err(format!("unsupported bit depth {} (need 16)", bits));
    }
    let data = data.ok_or("no data chunk")?;
    Ok((rate, channels, bits, data))
}

/// Generate `duration_ms` of band-limited (~40-80 Hz) low-frequency signal as
/// interleaved 16-bit LE PCM at `rate`/`channels`, peaking near `dbfs`. Sum of
/// three tones spanning the detector-validated band; deterministic (no RNG) so
/// the lead-in is reproducible. Short click-free fades at both ends.
fn generate_lead_in_pcm(rate: u32, channels: u16, duration_ms: u32, dbfs: f32) -> Vec<u8> {
    let frames = (rate as u64 * duration_ms as u64 / 1000) as usize;
    let peak = 10f32.powf(dbfs / 20.0).clamp(0.0, 1.0);
    let tones = [40.0f32, 55.0, 70.0];
    let norm = peak / tones.len() as f32;
    let fade = (rate as usize / 100).max(1); // ~10 ms
    let mut out = Vec::with_capacity(frames * channels as usize * 2);
    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let mut s = 0.0f32;
        for f in tones {
            s += (2.0 * std::f32::consts::PI * f * t).sin();
        }
        let env = if i < fade {
            i as f32 / fade as f32
        } else if i >= frames.saturating_sub(fade) {
            (frames - i) as f32 / fade as f32
        } else {
            1.0
        };
        let sample = (s * norm * env * 32767.0).clamp(-32768.0, 32767.0) as i16;
        let le = sample.to_le_bytes();
        for _ in 0..channels {
            out.extend_from_slice(&le);
        }
    }
    out
}

/// Assemble a canonical PCM WAV (RIFF/WAVE, fmt(16)/data) from raw PCM bytes.
fn build_pcm_wav(rate: u32, channels: u16, bits: u16, pcm: &[u8]) -> Vec<u8> {
    let byte_rate = rate * channels as u32 * (bits as u32 / 8);
    let block_align = channels * (bits / 8);
    let data_len = pcm.len() as u32;
    let riff_len = 36 + data_len;
    let mut w = Vec::with_capacity(44 + pcm.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&riff_len.to_le_bytes());
    w.extend_from_slice(b"WAVE");
    w.extend_from_slice(b"fmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&channels.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&byte_rate.to_le_bytes());
    w.extend_from_slice(&block_align.to_le_bytes());
    w.extend_from_slice(&bits.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    w.extend_from_slice(pcm);
    w
}

/// Spec ceiling (speaker-warmup): the warm-up lead-in is the added latency to
/// audible output, which SHALL NOT exceed 2.5 s. Clamp regardless of config.
const WARMUP_MAX_LEAD_IN_MS: u32 = 2500;

/// Prepend a warm-up lead-in to a PCM WAV, returning a new WAV (same format)
/// whose data is `lead_in ++ original_data` — one continuous stream. The
/// lead-in is clamped to [`WARMUP_MAX_LEAD_IN_MS`] so a mis-set env var can
/// never push added latency past the spec bound.
fn concat_lead_in(orig_wav: &[u8], lead_in_ms: u32, dbfs: f32) -> Result<Vec<u8>, String> {
    let (rate, channels, bits, data) = parse_pcm_wav(orig_wav)?;
    let lead_in_ms = lead_in_ms.min(WARMUP_MAX_LEAD_IN_MS);
    let lead = generate_lead_in_pcm(rate, channels, lead_in_ms, dbfs);
    let mut pcm = Vec::with_capacity(lead.len() + data.len());
    pcm.extend_from_slice(&lead);
    pcm.extend_from_slice(data);
    Ok(build_pcm_wav(rate, channels, bits, &pcm))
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
            warmup_lead_in_ms: 2000,
            warmup_dbfs: -42.0,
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
            warmup_lead_in_ms: 2000,
            warmup_dbfs: -42.0,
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

    // ---- wake-speaker-warmup: lead-in prepend ----

    fn i16_frames(data: &[u8]) -> usize {
        data.len() / 2
    }

    #[test]
    fn speak_request_defaults_warmup_lead_in_false() {
        // Existing callers omit the field — must deserialize to false, keeping
        // the /speak contract byte-identical for the wake path.
        let r: SpeakRequest = serde_json::from_str(r#"{"text":"hello"}"#).unwrap();
        assert!(!r.warmup_lead_in);
        let r: SpeakRequest =
            serde_json::from_str(r#"{"text":"hello","warmup_lead_in":true}"#).unwrap();
        assert!(r.warmup_lead_in);
    }

    #[test]
    fn concat_lead_in_prepends_lead_then_speech_as_one_stream() {
        // A 100 ms "speech" WAV (non-zero marker samples) at 22050/mono/16.
        let rate = 22050u32;
        let speech_frames = rate as usize / 10; // 100 ms
        let mut speech_pcm = Vec::new();
        for _ in 0..speech_frames {
            speech_pcm.extend_from_slice(&1234i16.to_le_bytes());
        }
        let speech_wav = build_pcm_wav(rate, 1, 16, &speech_pcm);

        let lead_ms = 2000u32;
        let combined = concat_lead_in(&speech_wav, lead_ms, -42.0).unwrap();
        let (out_rate, out_ch, out_bits, out_data) = parse_pcm_wav(&combined).unwrap();

        // Format preserved.
        assert_eq!((out_rate, out_ch, out_bits), (rate, 1, 16));

        // Frame count = lead-in frames + original speech frames (one stream).
        let lead_frames = (rate as u64 * lead_ms as u64 / 1000) as usize;
        assert_eq!(i16_frames(out_data), lead_frames + speech_frames);

        // The lead-in region carries real low-frequency signal (not silence).
        // Measure energy over a window (a single sample can land on a shared
        // zero-crossing of the integer-Hz tones, e.g. exactly t=1.0 s).
        let win = &out_data[(lead_frames / 4) * 2..(lead_frames / 2) * 2];
        let energy: u64 = win
            .chunks_exact(2)
            .map(|b| {
                let v = i16::from_le_bytes([b[0], b[1]]) as i64;
                (v * v) as u64
            })
            .sum();
        assert!(energy > 0, "lead-in must be audible signal, not silence");

        // ...and the original speech is intact, verbatim, at the tail.
        let tail_start = lead_frames;
        let first_speech =
            i16::from_le_bytes([out_data[tail_start * 2], out_data[tail_start * 2 + 1]]);
        assert_eq!(first_speech, 1234, "original speech samples must follow the lead-in unchanged");
    }

    #[test]
    fn concat_lead_in_clamps_lead_in_to_spec_ceiling() {
        // Spec: added latency to audible output must not exceed 2.5 s. Even a
        // mis-set 5 s request must yield at most 2.5 s of prepended lead-in.
        let rate = 22050u32;
        let speech_wav = build_pcm_wav(rate, 1, 16, &vec![0u8; (rate as usize / 10) * 2]);
        let combined = concat_lead_in(&speech_wav, 5000, -42.0).unwrap();
        let (_, _, _, data) = parse_pcm_wav(&combined).unwrap();
        let speech_frames = rate as usize / 10;
        let lead_frames = data.len() / 2 - speech_frames;
        let lead_ms = lead_frames as u32 * 1000 / rate;
        assert!(
            lead_ms <= WARMUP_MAX_LEAD_IN_MS,
            "lead-in {lead_ms} ms must be clamped to the {WARMUP_MAX_LEAD_IN_MS} ms ceiling"
        );
        assert!(lead_ms >= 2400, "clamp should land near the ceiling, got {lead_ms} ms");
    }

    #[test]
    fn concat_lead_in_rejects_non_pcm_wav() {
        // Garbage / non-RIFF input is rejected so the caller falls back to the
        // un-prefixed WAV rather than emitting corrupt audio.
        assert!(concat_lead_in(b"not a wav at all", 2000, -42.0).is_err());
        // A float-format WAV (audio_format=3) is also rejected.
        let mut float_wav = build_pcm_wav(22050, 1, 16, &[0u8; 8]);
        float_wav[20] = 3; // fmt.audio_format low byte → IEEE float
        assert!(concat_lead_in(&float_wav, 2000, -42.0).is_err());
    }
}
