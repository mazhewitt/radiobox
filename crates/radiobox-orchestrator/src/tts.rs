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
            TtsError::Validation { .. } => "validation",
            TtsError::ModelUnavailable { .. } => "model_unavailable",
            TtsError::SynthesisFailed { .. } => "synthesis_failed",
            TtsError::AudioUnavailable { .. } => "audio_unavailable",
            TtsError::PlaybackFailed { .. } => "playback_failed",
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

    /// Check health of the TTS service
    pub async fn health(&self) -> Result<HealthResponse, TtsError> {
        if !self.enabled {
            return Err(TtsError::Unreachable {
                base_url: self.base_url.clone(),
            });
        }

        let url = format!("{}/health", self.base_url.trim_end_matches('/'));
        let response =
            self.client
                .get(&url)
                .send()
                .await
                .map_err(|_err| TtsError::Unreachable {
                    base_url: self.base_url.clone(),
                })?;

        if !response.status().is_success() {
            return Err(TtsError::Unreachable {
                base_url: self.base_url.clone(),
            });
        }

        let health = response
            .json::<HealthResponse>()
            .await
            .map_err(|err| TtsError::Internal {
                message: format!("Failed to parse health response: {}", err),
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
        let response = req.send().await.map_err(|_err| TtsError::Unreachable {
            base_url: self.base_url.clone(),
        })?;

        let status = response.status();
        if !status.is_success() {
            // Try to parse error response
            match response.json::<ErrorResponse>().await {
                Ok(error) => return Err(map_error(&error)),
                Err(_) => {
                    return Err(TtsError::Internal {
                        message: format!("HTTP {}", status),
                    })
                }
            }
        }

        let speak_response =
            response
                .json::<SpeakResponse>()
                .await
                .map_err(|err| TtsError::Internal {
                    message: format!("Failed to parse speak response: {}", err),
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
        _ => TtsError::Internal {
            message: error.message.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tts_error_display() {
        let err = TtsError::Unreachable {
            base_url: "http://localhost:8091".to_string(),
        };
        assert!(err.to_string().contains("unreachable"));
    }
}
