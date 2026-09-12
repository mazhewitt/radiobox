use anyhow::Result;
use radiobox_common::span::current_turn_id;
use radiobox_common::TURN_ID_HEADER;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::config::Config;

/// TTS service response for successful speak calls
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakResponse {
    pub success: bool,
    pub duration_ms: u64,
    pub audio_out: String,
    pub voice: String,
    pub chars: usize,
}

/// TTS service health response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ready: bool,
    pub audio_out: String,
    pub model_path: String,
    pub voice: String,
}

/// Typed TTS error types
#[derive(Debug, Clone, thiserror::Error)]
pub enum TtsError {
    #[error("TTS service unreachable at {base_url}")]
    Unreachable { base_url: String },

    #[error("TTS request to {base_url} timed out after {timeout_secs}s")]
    Timeout { base_url: String, timeout_secs: u64 },

    #[error("TTS service returned validation error: {message}")]
    Validation { message: String },

    #[error("TTS model unavailable: {message}")]
    ModelUnavailable { message: String },

    #[error("TTS synthesis failed: {message}")]
    SynthesisFailed { message: String },

    #[error("Audio backend unavailable: {message}")]
    AudioUnavailable { message: String },

    #[error("Playback failed: {message}")]
    PlaybackFailed { message: String },

    /// vm-piper-speak-hang: the Piper service bounded its two child processes
    /// and now names the stalled stage. Distinct from [`TtsError::Timeout`],
    /// which is the CLIENT's RADIOBOX_TTS_TIMEOUT_SECS budget expiring.
    #[error("TTS synthesis stalled: {message}")]
    SynthesisTimeout { message: String },

    #[error("TTS playback stalled: {message}")]
    PlaybackTimeout { message: String },

    #[error("TTS internal error: {message}")]
    Internal { message: String },
}

/// TTS diagnostic information attached to voice-bridge results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsDiagnostic {
    pub attempted: bool,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_out: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chars: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<TtsDiagnosticError>,
}

/// Typed TTS failure details safe to expose as command diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsDiagnosticError {
    pub kind: String,
    pub message: String,
}

/// Additive diagnostic shape for requests that make multiple TTS attempts.
/// Populated only when more than one speech call occurred in a single request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsAttempts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<TtsDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<TtsDiagnostic>,
}

impl TtsDiagnostic {
    pub fn success(response: SpeakResponse) -> Self {
        Self {
            attempted: true,
            success: true,
            duration_ms: Some(response.duration_ms),
            audio_out: Some(response.audio_out),
            voice: Some(response.voice),
            chars: Some(response.chars),
            error: None,
        }
    }

    pub fn failure(error: TtsError) -> Self {
        Self {
            attempted: true,
            success: false,
            duration_ms: None,
            audio_out: None,
            voice: None,
            chars: None,
            error: Some(TtsDiagnosticError {
                kind: error.kind().to_string(),
                message: error.to_string(),
            }),
        }
    }

    /// The orchestrator-side Piper gate (design Decision 7) skipped this
    /// turn's synthesis because a newer turn superseded it. `attempted` is
    /// false — Piper was never invoked — and this is NOT a failure: the
    /// command still succeeded, the prose was simply not spoken because a
    /// fresher answer owns the speaker.
    pub fn skipped_superseded() -> Self {
        Self {
            attempted: false,
            success: false,
            duration_ms: None,
            audio_out: None,
            voice: Some("skipped_superseded".to_string()),
            chars: None,
            error: None,
        }
    }
}

impl TtsError {
    pub fn kind(&self) -> &'static str {
        match self {
            TtsError::Unreachable { .. } => "tts_unreachable",
            TtsError::Timeout { .. } => "tts_timeout",
            TtsError::Validation { .. } => "validation",
            TtsError::ModelUnavailable { .. } => "model_unavailable",
            TtsError::SynthesisFailed { .. } => "synthesis_failed",
            TtsError::AudioUnavailable { .. } => "audio_unavailable",
            TtsError::PlaybackFailed { .. } => "playback_failed",
            TtsError::SynthesisTimeout { .. } => "synthesis_timeout",
            TtsError::PlaybackTimeout { .. } => "playback_timeout",
            TtsError::Internal { .. } => "internal",
        }
    }
}

/// Build a TTS client from config
pub fn build_client(config: &Config) -> TtsClient {
    TtsClient::new(config)
}

/// TTS client for making HTTP requests to the Piper service
#[derive(Debug)]
pub struct TtsClient {
    client: reqwest::Client,
    base_url: String,
    enabled: bool,
    timeout: Duration,
}

impl TtsClient {
    pub fn new(config: &Config) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(config.tts_timeout_secs))
                .build()
                .expect("TTS client should build"),
            base_url: config.tts_url.clone(),
            enabled: config.tts_enabled,
            timeout: Duration::from_secs(config.tts_timeout_secs),
        }
    }

    /// Check if TTS is enabled
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Get the base URL of the TTS service
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Get the timeout for TTS requests
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// reqwest applies the client-level timeout "from when the request starts
    /// connecting until the response body has finished", so BOTH `.send()` and
    /// the subsequent `.json()` body read can fail with `is_timeout()`. Return
    /// the distinct `Timeout` variant for those; every other transport failure
    /// keeps whatever mapping its call site already had.
    fn timeout_if(&self, err: &reqwest::Error) -> Option<TtsError> {
        err.is_timeout().then(|| TtsError::Timeout {
            base_url: self.base_url.clone(),
            timeout_secs: self.timeout.as_secs(),
        })
    }

    /// Check health of the TTS service
    pub async fn health(&self) -> Result<HealthResponse, TtsError> {
        if !self.enabled {
            return Err(TtsError::Unreachable {
                base_url: self.base_url.clone(),
            });
        }

        let url = format!("{}/health", self.base_url.trim_end_matches('/'));
        let response = self.client.get(&url).send().await.map_err(|err| {
            self.timeout_if(&err)
                .unwrap_or_else(|| TtsError::Unreachable {
                    base_url: self.base_url.clone(),
                })
        })?;

        if !response.status().is_success() {
            return Err(TtsError::Unreachable {
                base_url: self.base_url.clone(),
            });
        }

        let health = response.json::<HealthResponse>().await.map_err(|err| {
            self.timeout_if(&err).unwrap_or_else(|| TtsError::Internal {
                message: format!("Failed to parse health response: {}", err),
            })
        })?;

        Ok(health)
    }

    /// Speak text through the TTS service (no warm-up lead-in — wake-path
    /// replies are covered by the satellite's wake-time warm-up).
    pub async fn speak(&self, text: &str) -> Result<SpeakResponse, TtsError> {
        self.speak_with_warmup(text, false).await
    }

    /// Speak text through the TTS service, optionally prepending a warm-up
    /// lead-in (wake-speaker-warmup). `warmup_lead_in` is set by the
    /// orchestrator for non-wake spoken output (WhatsApp / `/say`) when the
    /// amplifier's input gate is likely closed, so the reply is audible from
    /// its first phoneme.
    pub async fn speak_with_warmup(
        &self,
        text: &str,
        warmup_lead_in: bool,
    ) -> Result<SpeakResponse, TtsError> {
        if !self.enabled {
            return Err(TtsError::Unreachable {
                base_url: self.base_url.clone(),
            });
        }

        let url = format!("{}/speak", self.base_url.trim_end_matches('/'));

        let mut req = self
            .client
            .post(&url)
            .json(&serde_json::json!({ "text": text, "warmup_lead_in": warmup_lead_in }));
        if let Some(id) = current_turn_id() {
            req = req.header(TURN_ID_HEADER, id.to_string());
        }
        // Propagate this turn's epoch as metadata (forward-compat with an
        // epoch-aware Piper service). The AUTHORITATIVE Piper gate is the
        // orchestrator-side supersede check before this call (design
        // Decision 7) — Piper prose never reaches the satellite, so the
        // satellite cannot gate it. `0` = unstamped, header omitted.
        let epoch = crate::conversation::current_turn_epoch();
        if epoch > 0 {
            req = req.header("X-Radiobox-Epoch", epoch.to_string());
        }
        let response = req.send().await.map_err(|err| {
            self.timeout_if(&err)
                .unwrap_or_else(|| TtsError::Unreachable {
                    base_url: self.base_url.clone(),
                })
        })?;

        let status = response.status();
        if !status.is_success() {
            // Try to parse error response
            match response.json::<ErrorResponse>().await {
                Ok(error) => return Err(map_error(&error)),
                Err(err) => {
                    return Err(self.timeout_if(&err).unwrap_or_else(|| TtsError::Internal {
                        message: format!("HTTP {}", status),
                    }))
                }
            }
        }

        let speak_response = response.json::<SpeakResponse>().await.map_err(|err| {
            self.timeout_if(&err).unwrap_or_else(|| TtsError::Internal {
                message: format!("Failed to parse speak response: {}", err),
            })
        })?;

        Ok(speak_response)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ErrorResponse {
    error: String,
    message: String,
}

fn map_error(error: &ErrorResponse) -> TtsError {
    match error.error.as_str() {
        "validation" => TtsError::Validation {
            message: error.message.clone(),
        },
        "model_unavailable" => TtsError::ModelUnavailable {
            message: error.message.clone(),
        },
        "synthesis_failed" => TtsError::SynthesisFailed {
            message: error.message.clone(),
        },
        "audio_unavailable" => TtsError::AudioUnavailable {
            message: error.message.clone(),
        },
        "playback_failed" => TtsError::PlaybackFailed {
            message: error.message.clone(),
        },
        "synthesis_timeout" => TtsError::SynthesisTimeout {
            message: error.message.clone(),
        },
        "playback_timeout" => TtsError::PlaybackTimeout {
            message: error.message.clone(),
        },
        _ => TtsError::Internal {
            message: error.message.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::Config;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn cfg_for(tts_url: String, tts_timeout_secs: u64) -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false,
            tts_url,
            tts_enabled: true,
            tts_timeout_secs,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir()
                .join(format!("radiobox-test-timer-{}.json", uuid::Uuid::new_v4())),
            satellite_url: "http://127.0.0.1:8081".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: true,
            asr_url: "http://127.0.0.1:8645".to_string(),
            asr_timeout_ms: 500,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir().join(format!(
                "radiobox-test-activations-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 100,
            activations_max_wav_bytes: 400_000,
            wake_phrase_strip_regex: String::new(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-test-preferences-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
        }
    }

    #[test]
    fn test_tts_error_display() {
        let err = TtsError::Unreachable {
            base_url: "http://localhost:8091".to_string(),
        };
        assert!(err.to_string().contains("unreachable"));
    }

    #[tokio::test]
    async fn speak_timeout_maps_to_tts_timeout_kind() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/speak"))
            .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(3)))
            .mount(&server)
            .await;

        let cfg = cfg_for(server.uri(), 1);
        let client = TtsClient::new(&cfg);

        let result = client.speak("hello").await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), "tts_timeout");
        assert!(!err.to_string().contains("unreachable"));
    }

    #[tokio::test]
    async fn speak_connect_failure_maps_to_tts_unreachable_kind() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let cfg = cfg_for(format!("http://{}", addr), 5);
        let client = TtsClient::new(&cfg);

        let result = client.speak("hello").await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), "tts_unreachable");
    }

    /// Serve one request: flush a complete set of response headers promising a
    /// body, then stall forever without writing it. reqwest applies its
    /// client-level timeout from connect through *body read*, so this drives
    /// the timeout into `.json()` rather than `.send()` — the shape wiremock's
    /// `set_delay` cannot produce, because it delays headers and body together.
    async fn spawn_body_stalling_server() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                use tokio::io::AsyncWriteExt;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 64\r\n\r\n",
                    )
                    .await;
                let _ = socket.flush().await;
                // Never write the body; hold the socket open so the client
                // times out mid-read rather than seeing a clean EOF.
                std::future::pending::<()>().await;
            }
        });
        format!("http://{}", addr)
    }

    #[tokio::test]
    async fn speak_body_stall_maps_to_tts_timeout_kind() {
        let uri = spawn_body_stalling_server().await;
        let cfg = cfg_for(uri, 1);
        let client = TtsClient::new(&cfg);

        let result = client.speak("hello").await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(
            err.kind(),
            "tts_timeout",
            "a stall after response headers must still read as a timeout, not `internal`"
        );
    }

    #[tokio::test]
    async fn health_body_stall_maps_to_tts_timeout_kind() {
        let uri = spawn_body_stalling_server().await;
        let cfg = cfg_for(uri, 1);
        let client = TtsClient::new(&cfg);

        let result = client.health().await;
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().kind(), "tts_timeout");
    }

    #[tokio::test]
    async fn health_timeout_maps_to_tts_timeout_kind() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/health"))
            .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(3)))
            .mount(&server)
            .await;

        let cfg = cfg_for(server.uri(), 1);
        let client = TtsClient::new(&cfg);

        let result = client.health().await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), "tts_timeout");
        assert!(!err.to_string().contains("unreachable"));
    }

    /// vm-piper-speak-hang: the Piper service now names the stalled stage
    /// (`synthesis_timeout` / `playback_timeout`) instead of collapsing a
    /// stall into `synthesis_failed`. Those must survive the HTTP boundary as
    /// queryable kinds, not land in the `_ =>` arm as `internal`.
    #[test]
    fn map_error_preserves_the_stage_named_by_a_piper_stall() {
        let synth = map_error(&ErrorResponse {
            error: "synthesis_timeout".to_string(),
            message: "piper synthesis did not finish within 30s".to_string(),
        });
        assert_eq!(synth.kind(), "synthesis_timeout");
        assert!(synth.to_string().contains("30s"), "{synth}");

        let play = map_error(&ErrorResponse {
            error: "playback_timeout".to_string(),
            message:
                "pw-play playback did not finish within 18.6s (bound = 13.6s of audio + 5s margin)"
                    .to_string(),
        });
        assert_eq!(play.kind(), "playback_timeout");
        assert!(play.to_string().contains("13.6s of audio"), "{play}");
    }

    /// A server-side stage stall is NOT the client's budget expiring: the
    /// spec'd `tts_timeout` means RADIOBOX_TTS_TIMEOUT_SECS ran out
    /// (spoken-response spec lines 27-34). Two events, two kinds.
    #[test]
    fn piper_stage_stalls_are_distinct_from_the_client_budget_timeout() {
        let client_budget = TtsError::Timeout {
            base_url: "http://127.0.0.1:8091".to_string(),
            timeout_secs: 10,
        };
        assert_eq!(client_budget.kind(), "tts_timeout");
        for stage in ["synthesis_timeout", "playback_timeout"] {
            let mapped = map_error(&ErrorResponse {
                error: stage.to_string(),
                message: "stalled".to_string(),
            });
            assert_eq!(mapped.kind(), stage);
            assert_ne!(mapped.kind(), client_budget.kind());
        }
    }

    /// The `_ =>` arm still exists for genuinely unknown server errors.
    #[test]
    fn map_error_still_falls_back_to_internal_for_unknown_kinds() {
        let unknown = map_error(&ErrorResponse {
            error: "something_new".to_string(),
            message: "boom".to_string(),
        });
        assert_eq!(unknown.kind(), "internal");
    }
}
