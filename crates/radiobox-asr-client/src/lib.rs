use std::time::Duration;

use thiserror::Error;
use tokio::sync::OnceCell;
use tonic::transport::{Channel, Endpoint};
use tonic::Request;
use tracing::debug;

pub mod proto {
    tonic::include_proto!("radiobox.asr.v1");
}

pub use proto::TranscribeResponse;
use proto::{asr_client::AsrClient as GrpcAsr, TranscribeRequest};
/// Re-exported because it appears in [`AsrClientError::ServerError`]'s public
/// signature — without it a consumer cannot match on `code` without taking its
/// own direct dependency on `tonic`.
pub use tonic::Code;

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

    /// Warm the ASR server: transcribe a throwaway silent WAV over the
    /// persistent channel and discard the transcript.
    ///
    /// This forces the whisper server to pay its first-call cost (Metal
    /// kernel compilation + model residency) here rather than on a real
    /// user turn. Reuses this client's channel, so the HTTP/2 connect is
    /// also warmed.
    ///
    /// `timeout_ms` should be **generous** (tens of seconds): the cold
    /// first call is exactly the latency we are absorbing, so it will
    /// routinely exceed the per-turn user timeout. Returns the same error
    /// variants as [`AsrClient::transcribe`]; callers warming in the
    /// background should log and ignore failures.
    pub async fn warmup(&self, timeout_ms: u64) -> Result<(), AsrClientError> {
        let wav = warmup_wav();
        self.transcribe(&wav, "", timeout_ms).await.map(|_| ())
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

/// Build a small self-contained silent WAV (16 kHz mono 16-bit PCM) for
/// warming the ASR server.
///
/// ~0.5 s of silence is enough to drive the whisper encode/decode forward
/// pass and pay the first-call kernel-compilation cost; the transcript
/// (empty) is discarded. Generated in-memory so there is no runtime file
/// dependency. Layout is the canonical 44-byte RIFF/WAVE header followed
/// by little-endian PCM samples.
pub fn warmup_wav() -> Vec<u8> {
    const SAMPLE_RATE: u32 = 16_000;
    const BITS_PER_SAMPLE: u16 = 16;
    const CHANNELS: u16 = 1;
    const SAMPLES: u32 = SAMPLE_RATE / 2; // 0.5 s

    let byte_rate = SAMPLE_RATE * u32::from(CHANNELS) * u32::from(BITS_PER_SAMPLE) / 8;
    let block_align = CHANNELS * BITS_PER_SAMPLE / 8;
    let data_len = SAMPLES * u32::from(block_align);
    let riff_len = 36 + data_len;

    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // audio format = PCM
    wav.extend_from_slice(&CHANNELS.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.resize(44 + data_len as usize, 0); // silence
    wav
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

    #[test]
    fn warmup_wav_is_a_well_formed_16k_mono_wav() {
        let wav = warmup_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        // sample rate at offset 24 (LE u32)
        let sample_rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
        assert_eq!(sample_rate, 16_000);
        // channels at offset 22 (LE u16)
        let channels = u16::from_le_bytes(wav[22..24].try_into().unwrap());
        assert_eq!(channels, 1);
        // bits-per-sample at offset 34 (LE u16)
        let bits = u16::from_le_bytes(wav[34..36].try_into().unwrap());
        assert_eq!(bits, 16);
        // 0.5 s of 16-bit mono @16 kHz = 8000 samples = 16000 data bytes
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap());
        assert_eq!(data_len, 16_000);
        assert_eq!(wav.len(), 44 + 16_000);
        // payload is silence
        assert!(wav[44..].iter().all(|&b| b == 0));
    }

    #[tokio::test]
    async fn warmup_is_a_clean_error_when_no_server_listening() {
        // Background warmers must get a recoverable error, never a panic,
        // when the ASR server is unreachable.
        let client = AsrClient::new("http://127.0.0.1:1").expect("URL parses");
        let err = client.warmup(250).await.expect_err("no server should fail");
        match err {
            AsrClientError::Unavailable { .. } | AsrClientError::Timeout { .. } => {}
            other => panic!("expected Unavailable/Timeout, got {other:?}"),
        }
    }

    /// Live-server warmup. Skipped unless `RADIOBOX_ASR_URL` is set
    /// (`make asr-server-dev`), mirroring `transcribe_against_real_server`.
    #[tokio::test]
    async fn warmup_succeeds_against_a_live_server() {
        let url = match std::env::var("RADIOBOX_ASR_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("skipping: set RADIOBOX_ASR_URL to a running radiobox-asr-server");
                return;
            }
        };
        let client = AsrClient::new(url).expect("URL parses");
        // Generous timeout — the first call pays cold-start cost.
        client
            .warmup(30_000)
            .await
            .expect("warmup against live server");
    }
}
