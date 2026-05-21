use std::time::Duration;

use thiserror::Error;
use tokio::sync::OnceCell;
use tonic::transport::{Channel, Endpoint};
use tonic::{Code, Request};
use tracing::debug;

pub mod proto {
    tonic::include_proto!("radiobox.asr.v1");
}

pub use proto::TranscribeResponse;
use proto::{asr_client::AsrClient as GrpcAsr, TranscribeRequest};

const X_RADIOBOX_TURN: &str = "x-radiobox-turn";

#[derive(Debug, Error)]
pub enum AsrClientError {
    #[error("ASR call timed out after {timeout_ms}ms")]
    Timeout { timeout_ms: u64 },
    #[error("ASR server unreachable at {url}: {message}")]
    Unavailable { url: String, message: String },
    #[error("ASR server returned {code:?}: {message}")]
    ServerError { code: Code, message: String },
    #[error("ASR response was malformed: {0}")]
    InvalidResponse(String),
}

/// Persistent ASR gRPC client: owns a single [`tonic::transport::Channel`]
/// and reuses it across every [`AsrClient::transcribe`] call.
///
/// HTTP/2 multiplexes all RPCs over one TCP connection, so the connect
/// cost is paid once (lazily, on first use) and amortised over every
/// subsequent voice turn.
///
/// Reconnect semantics (tonic 0.12, confirmed by reading
/// `tonic::transport::channel::reconnect`): on transport drop the
/// channel retries on the *next* RPC, but the call that triggers the
/// reconnect attempt returns `tonic::Code::Unavailable` to its caller —
/// it is **not** transparent end-to-end. In practice this means: if the
/// ASR server bounces, the first user voice turn after the bounce gets
/// an `Unavailable` error (handled by the orchestrator's `AsrFallback`),
/// and the second turn succeeds. No manual retry wrapper is added here —
/// the orchestrator's fallback path is the right place to express that
/// policy.
///
/// Construction is cheap and synchronous: the URL is parsed eagerly but
/// the TCP+HTTP/2 handshake is deferred to the first `transcribe()` call.
/// That keeps orchestrator boot resilient to a temporarily-unreachable
/// ASR server (matching the pre-change behaviour where the orchestrator
/// happily booted with no ASR).
#[derive(Debug)]
pub struct AsrClient {
    url: String,
    // `tokio::sync::OnceCell` so the underlying tonic Channel — which
    // calls `hyper_util::HttpConnector::new()` and therefore needs a
    // tokio runtime handle — is built on the first async transcribe()
    // call rather than at synchronous construction time. Lets test
    // harnesses build `ServerState` outside a Tokio runtime.
    channel: OnceCell<Channel>,
}

impl AsrClient {
    /// Build a persistent ASR client against `url`.
    ///
    /// Returns `Err(InvalidResponse)` only for an unparseable URL — connect
    /// failures surface lazily on the first `transcribe()` call.
    pub fn new(url: impl Into<String>) -> Result<Self, AsrClientError> {
        let url = url.into();
        // Validate URL eagerly so misconfiguration fails at boot, not
        // at the first voice turn — but don't materialise the Channel
        // yet (that needs a Tokio runtime; see field comment).
        Endpoint::from_shared(url.clone())
            .map_err(|e| AsrClientError::InvalidResponse(format!("bad URL {url}: {e}")))?;
        Ok(Self {
            url,
            channel: OnceCell::new(),
        })
    }

    async fn channel(&self) -> &Channel {
        self.channel
            .get_or_init(|| async {
                Endpoint::from_shared(self.url.clone())
                    .expect("URL validated in AsrClient::new")
                    .connect_lazy()
            })
            .await
    }

    /// Issue one transcription RPC over the persistent channel.
    ///
    /// `wav` is the complete WAV (16 kHz mono 16-bit PCM, including the
    /// RIFF header). `turn_id` is propagated as the `x-radiobox-turn`
    /// gRPC metadata header for span correlation; pass `""` if there is
    /// no current turn. `timeout_ms` bounds the entire RPC including any
    /// lazy connect on first use.
    pub async fn transcribe(
        &self,
        wav: &[u8],
        turn_id: &str,
        timeout_ms: u64,
    ) -> Result<TranscribeResponse, AsrClientError> {
        let timeout = Duration::from_millis(timeout_ms);

        let channel = self.channel().await.clone();
        let mut grpc = GrpcAsr::new(channel);

        let mut request = Request::new(TranscribeRequest {
            audio_wav: wav.to_vec(),
            turn_id: turn_id.to_string(),
        });
        if !turn_id.is_empty() {
            // gRPC metadata keys/values must be ASCII; turn_ids are UUIDs.
            if let Ok(value) = turn_id.parse() {
                request.metadata_mut().insert(X_RADIOBOX_TURN, value);
            }
        }
        request.set_timeout(timeout);

        debug!(url = %self.url, turn_id, bytes = wav.len(), "asr transcribe rpc");

        let response = match tokio::time::timeout(timeout, grpc.transcribe(request)).await {
            Ok(Ok(r)) => r.into_inner(),
            Ok(Err(status)) => return Err(map_status(status, &self.url, timeout_ms)),
            Err(_) => return Err(AsrClientError::Timeout { timeout_ms }),
        };

        Ok(response)
    }
}

/// One-shot convenience: build a throwaway [`AsrClient`] and call
/// `transcribe` once.
///
/// Kept for CLI/test callers (e.g. `radiobox-asr-server`'s `eval_asr`
/// binary) that don't need a long-lived client. Production callers in
/// the orchestrator hold an [`AsrClient`] in `ServerState` and call
/// `transcribe(...)` on it directly to reuse the channel.
pub async fn transcribe(
    url: &str,
    wav: &[u8],
    turn_id: &str,
    timeout_ms: u64,
) -> Result<TranscribeResponse, AsrClientError> {
    let client = AsrClient::new(url)?;
    client.transcribe(wav, turn_id, timeout_ms).await
}

fn map_status(status: tonic::Status, url: &str, timeout_ms: u64) -> AsrClientError {
    match status.code() {
        Code::DeadlineExceeded => AsrClientError::Timeout { timeout_ms },
        Code::Unavailable => AsrClientError::Unavailable {
            url: url.to_string(),
            message: status.message().to_owned(),
        },
        code => AsrClientError::ServerError {
            code,
            message: status.message().to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_unavailable_when_no_server_listening() {
        // Pick an unbound high port and confirm we surface Unavailable/Timeout,
        // not panic. Uses the one-shot wrapper for back-compat.
        let err = transcribe("http://127.0.0.1:1", &[0; 44], "", 250)
            .await
            .unwrap_err();
        match err {
            AsrClientError::Unavailable { .. } | AsrClientError::Timeout { .. } => {}
            other => panic!("expected Unavailable/Timeout, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn persistent_client_returns_unavailable_when_no_server_listening() {
        let client = AsrClient::new("http://127.0.0.1:1").expect("URL parses");
        let err = client
            .transcribe(&[0; 44], "", 250)
            .await
            .expect_err("no server should fail");
        match err {
            AsrClientError::Unavailable { .. } | AsrClientError::Timeout { .. } => {}
            other => panic!("expected Unavailable/Timeout, got {other:?}"),
        }
    }
}
