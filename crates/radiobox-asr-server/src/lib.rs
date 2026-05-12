use std::io::Cursor;
use std::sync::Arc;
use std::time::Instant;

use thiserror::Error;
use tokio::sync::Mutex;
use tonic::{Request, Response, Status};
use tracing::{debug, info};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

pub mod proto {
    tonic::include_proto!("radiobox.asr.v1");
}

use proto::asr_server::Asr;
use proto::{TranscribeRequest, TranscribeResponse};

pub use proto::asr_server::AsrServer;

/// Default model id reported back in [`TranscribeResponse::model_id`].
pub const DEFAULT_MODEL_ID: &str = "whisper.cpp/ggml-base.en";

#[derive(Debug, Error)]
pub enum LoadError {
    #[error("failed to load whisper model from {path}: {source}")]
    Model {
        path: String,
        #[source]
        source: whisper_rs::WhisperError,
    },
    #[error("failed to create whisper state: {0}")]
    State(#[source] whisper_rs::WhisperError),
}

pub struct AsrService {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<WhisperState>,
    model_id: String,
    n_threads: i32,
    // Hold the context alive for the lifetime of the state. WhisperState borrows
    // from this conceptually, but whisper-rs uses `Arc<WhisperContext>` internally
    // so keeping the field is enough.
    _ctx: Arc<WhisperContext>,
}

impl AsrService {
    /// Load the model from `model_path` and return a service ready to handle RPCs.
    pub fn load(model_path: &str, model_id: impl Into<String>) -> Result<Self, LoadError> {
        let model_id = model_id.into();
        info!(model_path, model_id, "loading whisper model");

        let mut params = WhisperContextParameters::default();
        params.use_gpu(true);
        let ctx = WhisperContext::new_with_params(model_path, params).map_err(|source| {
            LoadError::Model {
                path: model_path.to_owned(),
                source,
            }
        })?;
        let state = ctx.create_state().map_err(LoadError::State)?;

        // 4 threads is whisper.cpp's default and matches well with M-series perf cores
        // — Metal does the heavy lifting, threads only handle pre/post-processing.
        let n_threads = 4;

        Ok(Self {
            inner: Arc::new(Inner {
                state: Mutex::new(state),
                model_id,
                n_threads,
                _ctx: Arc::new(ctx),
            }),
        })
    }

    /// Run inference on a complete in-memory WAV (16 kHz, mono, 16-bit PCM).
    /// Returns the lowercased, trimmed transcript and the server-measured duration.
    pub async fn transcribe_wav(
        &self,
        wav_bytes: &[u8],
    ) -> Result<(String, u32), TranscribeError> {
        let start = Instant::now();
        let samples = decode_wav_to_f32(wav_bytes)?;

        let mut state = self.inner.state.lock().await;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(self.inner.n_threads);
        params.set_language(Some("en"));
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_suppress_blank(true);

        state
            .full(params, &samples)
            .map_err(TranscribeError::Inference)?;

        let mut text = String::new();
        for segment in state.as_iter() {
            let s = segment
                .to_str()
                .map_err(TranscribeError::Inference)?;
            text.push_str(s);
        }
        let transcript = text.trim().to_lowercase();
        let dur_ms = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
        Ok((transcript, dur_ms))
    }
}

#[derive(Debug, Error)]
pub enum TranscribeError {
    #[error("invalid WAV: {0}")]
    InvalidWav(String),
    #[error("whisper inference failed: {0}")]
    Inference(#[source] whisper_rs::WhisperError),
}

impl From<TranscribeError> for Status {
    fn from(err: TranscribeError) -> Self {
        match err {
            TranscribeError::InvalidWav(msg) => Status::invalid_argument(msg),
            TranscribeError::Inference(e) => Status::internal(format!("inference failed: {e}")),
        }
    }
}

#[tonic::async_trait]
impl Asr for AsrService {
    async fn transcribe(
        &self,
        request: Request<TranscribeRequest>,
    ) -> Result<Response<TranscribeResponse>, Status> {
        let req = request.into_inner();
        let turn_id = req.turn_id;
        let wav_bytes = req.audio_wav;
        debug!(turn_id, bytes = wav_bytes.len(), "transcribe rpc received");

        let (transcript, dur_ms) = self
            .transcribe_wav(&wav_bytes)
            .await
            .map_err(Status::from)?;

        info!(
            turn_id,
            dur_ms,
            transcript_len = transcript.len(),
            transcript = %transcript,
            "transcribe rpc complete"
        );

        Ok(Response::new(TranscribeResponse {
            transcript,
            dur_ms,
            model_id: self.inner.model_id.clone(),
        }))
    }
}

/// Decode a complete in-memory WAV into mono f32 samples normalised to `[-1.0, 1.0]`.
/// Rejects anything that isn't 16 kHz / mono / 16-bit PCM.
fn decode_wav_to_f32(wav_bytes: &[u8]) -> Result<Vec<f32>, TranscribeError> {
    let reader = hound::WavReader::new(Cursor::new(wav_bytes))
        .map_err(|e| TranscribeError::InvalidWav(format!("WAV header: {e}")))?;
    let spec = reader.spec();
    if spec.sample_rate != 16_000 {
        return Err(TranscribeError::InvalidWav(format!(
            "expected sample_rate=16000, got {}",
            spec.sample_rate
        )));
    }
    if spec.channels != 1 {
        return Err(TranscribeError::InvalidWav(format!(
            "expected channels=1, got {}",
            spec.channels
        )));
    }
    if spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int {
        return Err(TranscribeError::InvalidWav(format!(
            "expected 16-bit PCM int, got bits={} format={:?}",
            spec.bits_per_sample, spec.sample_format
        )));
    }

    let samples: Result<Vec<i16>, _> = reader.into_samples::<i16>().collect();
    let samples =
        samples.map_err(|e| TranscribeError::InvalidWav(format!("sample decode: {e}")))?;
    Ok(samples
        .into_iter()
        .map(|s| s as f32 / 32_768.0)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_sample_rate() {
        let mut buf = Vec::new();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        {
            let mut writer = hound::WavWriter::new(Cursor::new(&mut buf), spec).unwrap();
            for _ in 0..16_000 {
                writer.write_sample(0i16).unwrap();
            }
            writer.finalize().unwrap();
        }
        let err = decode_wav_to_f32(&buf).unwrap_err();
        match err {
            TranscribeError::InvalidWav(msg) => assert!(msg.contains("16000")),
            other => panic!("expected InvalidWav, got {other:?}"),
        }
    }

    #[test]
    fn rejects_non_wav_bytes() {
        // Spec scenario "Server rejects unsupported audio formats": malformed header
        // (here: not a RIFF container at all). Should surface as InvalidWav, mapped
        // to gRPC INVALID_ARGUMENT.
        let garbage = b"this is not a wav file";
        let err = decode_wav_to_f32(garbage).unwrap_err();
        assert!(matches!(err, TranscribeError::InvalidWav(_)));
    }

    #[test]
    fn rejects_8bit_wav() {
        let mut buf = Vec::new();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 8,
            sample_format: hound::SampleFormat::Int,
        };
        {
            let mut writer = hound::WavWriter::new(Cursor::new(&mut buf), spec).unwrap();
            for _ in 0..16_000 {
                writer.write_sample(0i8).unwrap();
            }
            writer.finalize().unwrap();
        }
        let err = decode_wav_to_f32(&buf).unwrap_err();
        match err {
            TranscribeError::InvalidWav(msg) => {
                assert!(msg.contains("16") || msg.contains("bits"), "got: {msg}");
            }
            other => panic!("expected InvalidWav, got {other:?}"),
        }
    }

    #[test]
    fn rejects_float_wav() {
        let mut buf = Vec::new();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        {
            let mut writer = hound::WavWriter::new(Cursor::new(&mut buf), spec).unwrap();
            for _ in 0..16_000 {
                writer.write_sample(0.0_f32).unwrap();
            }
            writer.finalize().unwrap();
        }
        let err = decode_wav_to_f32(&buf).unwrap_err();
        assert!(matches!(err, TranscribeError::InvalidWav(_)));
    }

    #[test]
    fn invalid_wav_maps_to_grpc_invalid_argument() {
        // Locks the gRPC-layer contract from the asr-server spec scenario
        // "Server rejects unsupported audio formats" — a TranscribeError::InvalidWav
        // MUST surface to clients as gRPC INVALID_ARGUMENT, not INTERNAL.
        let err = TranscribeError::InvalidWav("expected sample_rate=16000, got 48000".to_string());
        let status: Status = err.into();
        assert_eq!(status.code(), tonic::Code::InvalidArgument);
        assert!(status.message().contains("16000"));
    }

    #[test]
    fn rejects_stereo() {
        let mut buf = Vec::new();
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        {
            let mut writer = hound::WavWriter::new(Cursor::new(&mut buf), spec).unwrap();
            for _ in 0..16_000 {
                writer.write_sample(0i16).unwrap();
                writer.write_sample(0i16).unwrap();
            }
            writer.finalize().unwrap();
        }
        let err = decode_wav_to_f32(&buf).unwrap_err();
        match err {
            TranscribeError::InvalidWav(msg) => assert!(msg.contains("channels")),
            other => panic!("expected InvalidWav, got {other:?}"),
        }
    }

    /// Live model test (task 2.6). Skipped unless `RADIOBOX_ASR_MODEL_PATH` is set.
    /// When set, loads the model and asserts a known sounds/ WAV transcribes to the
    /// expected substring. The required model is `ggml-base.en.bin` from the
    /// whisper.cpp model zoo.
    #[tokio::test]
    async fn transcribes_play_radio_4_when_model_available() {
        let model_path = match std::env::var("RADIOBOX_ASR_MODEL_PATH") {
            Ok(p) => p,
            Err(_) => {
                eprintln!(
                    "skipping live test: set RADIOBOX_ASR_MODEL_PATH to a ggml whisper model to run"
                );
                return;
            }
        };
        let svc = AsrService::load(&model_path, DEFAULT_MODEL_ID).expect("load model");
        let wav = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../sounds/play-radio-4.wav"
        ))
        .expect("read play-radio-4.wav");
        let (transcript, dur_ms) = svc.transcribe_wav(&wav).await.expect("transcribe");
        eprintln!("transcript={transcript:?} dur_ms={dur_ms}");
        assert!(
            transcript.contains("radio") && (transcript.contains("4") || transcript.contains("four")),
            "transcript should mention radio 4: {transcript:?}"
        );
    }
}
