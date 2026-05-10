use std::time::Duration;

use thiserror::Error;
use tonic::transport::{Channel, Endpoint};
use tonic::{Code, Request};
use tracing::debug;

pub mod proto {
    tonic::include_proto!("radiobox.asr.v1");
}

pub use proto::TranscribeResponse;
use proto::{asr_client::AsrClient, TranscribeRequest};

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

/// One-shot transcription RPC.
///
/// `url` is the server origin (e.g. `http://192.168.1.234:8645`).
/// `wav` is the complete WAV (16 kHz mono 16-bit PCM, including the RIFF header).
/// `turn_id` is propagated as the `x-radiobox-turn` gRPC metadata header for
/// span correlation; pass an empty string if there is no current turn.
/// `timeout_ms` bounds the entire RPC including connection establishment.
pub async fn transcribe(
    url: &str,
    wav: &[u8],
    turn_id: &str,
    timeout_ms: u64,
) -> Result<TranscribeResponse, AsrClientError> {
    let timeout = Duration::from_millis(timeout_ms);

    let endpoint = Endpoint::from_shared(url.to_string())
        .map_err(|e| AsrClientError::InvalidResponse(format!("bad URL {url}: {e}")))?
        .connect_timeout(timeout)
        .timeout(timeout);

    let channel: Channel = match tokio::time::timeout(timeout, endpoint.connect()).await {
        Ok(Ok(c)) => c,
        Ok(Err(source)) => {
            return Err(AsrClientError::Unavailable {
                url: url.to_string(),
                message: source.to_string(),
            });
        }
        Err(_) => return Err(AsrClientError::Timeout { timeout_ms }),
    };

    let mut client = AsrClient::new(channel);

    let mut request = Request::new(TranscribeRequest {
        audio_wav: wav.to_vec(),
        turn_id: turn_id.to_string(),
    });
    if !turn_id.is_empty() {
        // Lossy ASCII fallback: gRPC metadata keys/values must be ASCII; turn_ids are UUIDs.
        if let Ok(value) = turn_id.parse() {
            request.metadata_mut().insert(X_RADIOBOX_TURN, value);
        }
    }
    request.set_timeout(timeout);

    debug!(url, turn_id, bytes = wav.len(), "asr transcribe rpc");

    let response = match tokio::time::timeout(timeout, client.transcribe(request)).await {
        Ok(Ok(r)) => r.into_inner(),
        Ok(Err(status)) => {
            return Err(map_status(status));
        }
        Err(_) => return Err(AsrClientError::Timeout { timeout_ms }),
    };

    Ok(response)
}

fn map_status(status: tonic::Status) -> AsrClientError {
    match status.code() {
        Code::DeadlineExceeded => AsrClientError::Timeout { timeout_ms: 0 },
        Code::Unavailable => AsrClientError::Unavailable {
            url: String::new(),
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
        // Pick an unbound high port and confirm we surface Unavailable, not panic.
        let err = transcribe("http://127.0.0.1:1", &[0; 44], "", 250).await.unwrap_err();
        match err {
            AsrClientError::Unavailable { .. } | AsrClientError::Timeout { .. } => {}
            other => panic!("expected Unavailable/Timeout, got {other:?}"),
        }
    }
}
