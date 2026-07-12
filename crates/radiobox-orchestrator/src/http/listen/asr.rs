//! ASR step for `/listen`. The router (in `post_listen`) walks the skills
//! on the transcript text — the regex/LLM split lives inside each skill's
//! `try_dispatch`. ASR's job here is just to get a transcript (or decide
//! the fallback shape when transcription fails).
use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use radiobox_asr_client::AsrClientError;
use radiobox_common::span::SpanGuard;
use uuid::Uuid;

use crate::config::AsrFallback;
use crate::server::ServerState;

use super::super::errors::AppError;

/// Outcome of the ASR step.
pub(super) enum AsrOutcome {
    /// ASR succeeded — the transcript drives routing.
    Transcribed(crate::activations::AsrInfo),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=gemma_text` — route with a
    /// placeholder text.
    FallThroughText(String),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=error` — return this 5xx.
    ServeError(Response),
}

/// Run ASR + regex pre-parser. Emits `voice.asr` and `voice.regex_match` spans
/// per the latency-observability delta.
pub(super) async fn try_asr_fast_path(
    state: &Arc<ServerState>,
    wav: &[u8],
    turn_id: Uuid,
) -> AsrOutcome {
    let cfg = &state.config;
    let mut asr_span = SpanGuard::start("orchestrator", "voice.asr", turn_id);
    asr_span.set_attr("url", cfg.asr_url.clone());
    asr_span.set_attr("timeout_ms", cfg.asr_timeout_ms as i64);

    let resp = state
        .asr
        .transcribe(wav, &turn_id.to_string(), cfg.asr_timeout_ms)
        .await;

    let asr_info = match resp {
        Ok(r) => {
            asr_span.set_attr("transcript_len", r.transcript.len() as i64);
            asr_span.set_attr("dur_ms_server", r.dur_ms as i64);
            asr_span.set_attr("model_id", r.model_id.clone());
            asr_span.end(true);
            crate::activations::AsrInfo {
                engine: r.model_id,
                transcript: r.transcript.trim().to_lowercase(),
                dur_ms_server: r.dur_ms as u32,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "[listen] ASR fast-path failed");
            asr_span.set_attr("error", err.to_string());
            asr_span.end(false);
            return outcome_for_asr_error(cfg.asr_fallback, &err);
        }
    };
    AsrOutcome::Transcribed(asr_info)
}

/// Pure mapping from `RADIOBOX_ASR_FALLBACK` config to the dispatch outcome
/// when the ASR call itself failed (gRPC unreachable, timeout, server error).
/// Extracted so tests can lock the wiring without spinning up a server.
fn outcome_for_asr_error(fallback: AsrFallback, err: &AsrClientError) -> AsrOutcome {
    match fallback {
        AsrFallback::GemmaText => {
            AsrOutcome::FallThroughText("audio transcription unavailable".to_string())
        }
        AsrFallback::Error => AsrOutcome::ServeError(
            AppError::Internal {
                tool: None,
                message: format!("ASR unavailable: {err}"),
            }
            .into_response(),
        ),
    }
}

#[cfg(test)]
mod asr_fast_path_tests {
    //! Lock the ASR failure-fallback wiring. The regex/dispatch coverage
    //! that used to live here moved into the per-skill modules (each
    //! skill's `try_dispatch` is the regex surface now); this module
    //! retains only the ASR-error → AsrOutcome mapping that's the
    //! orchestrator's concern.
    use super::*;

    #[test]
    fn asr_failure_with_gemma_text_emits_placeholder_text() {
        let err = AsrClientError::Unavailable {
            url: "http://127.0.0.1:8645".to_string(),
            message: "connection refused".to_string(),
        };
        let outcome = outcome_for_asr_error(AsrFallback::GemmaText, &err);
        match outcome {
            AsrOutcome::FallThroughText(t) => {
                assert!(t.contains("transcription unavailable"));
            }
            other => panic!("expected FallThroughText, got: {}", outcome_kind(&other)),
        }
    }

    #[test]
    fn asr_failure_with_error_fallback_returns_serve_error() {
        let err = AsrClientError::Timeout { timeout_ms: 500 };
        let outcome = outcome_for_asr_error(AsrFallback::Error, &err);
        match outcome {
            AsrOutcome::ServeError(resp) => {
                assert!(resp.status().is_server_error());
            }
            other => panic!("expected ServeError, got: {}", outcome_kind(&other)),
        }
    }

    fn outcome_kind(o: &AsrOutcome) -> &'static str {
        match o {
            AsrOutcome::Transcribed(_) => "Transcribed",
            AsrOutcome::FallThroughText(_) => "FallThroughText",
            AsrOutcome::ServeError(_) => "ServeError",
        }
    }
}
