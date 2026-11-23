//! The orchestrator's warm loop warms whisper by submitting the small
//! embedded WAV to the ASR Transcribe RPC, throws the returned transcript
//! away, and leaves the shared `AsrClient` so the first real transcription
//! runs warm: on a server that has already done one Transcribe, over the
//! connection the warm opened.
//!
//! Drives `warm_inference_services` (the loop `run_server` spawns with
//! `state.asr`), not `AsrClient::warmup` directly. Its own binary because it
//! installs a thread-local tracing subscriber to see what the warm logs.

use axum::{routing::post, Json, Router};
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_asr_client::{warmup_wav, AsrClient};
use radiobox_orchestrator::server::warm_inference_services;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_stream::StreamExt;

/// What the stub whisper answers the warm with: distinctive, so any place
/// the orchestrator kept or logged it is visible.
const WARM_TRANSCRIPT: &str = "thank you for watching";

/// Records the audio of every Transcribe call. Answers the first (the warm)
/// with [`WARM_TRANSCRIPT`] and every later one with a real command.
#[derive(Clone, Default)]
struct RecordingAsr {
    seen: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[tonic::async_trait]
impl Asr for RecordingAsr {
    async fn transcribe(
        &self,
        req: tonic::Request<TranscribeRequest>,
    ) -> Result<tonic::Response<TranscribeResponse>, tonic::Status> {
        let mut seen = self.seen.lock().unwrap();
        seen.push(req.into_inner().audio_wav);
        let transcript = if seen.len() == 1 { WARM_TRANSCRIPT } else { "play radio four" };
        Ok(tonic::Response::new(TranscribeResponse {
            transcript: transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

/// Start the stub ASR server; returns its URL and a count of TCP accepts.
async fn start_asr(stub: RecordingAsr) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind ASR stub");
    let addr = listener.local_addr().expect("ASR stub addr");
    let accepts = Arc::new(AtomicUsize::new(0));
    let counter = accepts.clone();
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener).map(move |stream| {
        counter.fetch_add(1, Ordering::SeqCst);
        stream
    });
    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(AsrServer::new(stub))
            .serve_with_incoming(incoming)
            .await
            .expect("ASR stub serve")
    });
    (format!("http://{addr}"), accepts)
}

/// A reachable Ollama so the gemma half of the tick succeeds quietly.
async fn start_ollama() -> VoiceConfig {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind Ollama stub");
    let addr = listener.local_addr().expect("Ollama stub addr");
    let router = Router::new().route(
        "/api/chat",
        post(|Json(_body): Json<Value>| async {
            Json(json!({
                "message": { "role": "assistant", "content": "ok" },
                "done": true,
                "done_reason": "stop"
            }))
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    VoiceConfig {
        ollama_base_url: format!("http://{addr}"),
        model: "gemma4:e4b".to_string(),
        keep_alive: "24h".to_string(),
        request_timeout_secs: 5,
    }
}

/// Records every tracing event as `(message, every field rendered)`.
#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<(String, String)>>>);

impl LogCapture {
    fn has_message(&self, message: &str) -> bool {
        self.0.lock().unwrap().iter().any(|(m, _)| m == message)
    }

    fn mentioning(&self, text: &str) -> Vec<(String, String)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, fields)| fields.contains(text))
            .cloned()
            .collect()
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for LogCapture {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        #[derive(Default)]
        struct Fields {
            message: String,
            all: String,
        }
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                let rendered = format!("{value:?}");
                if field.name() == "message" {
                    self.message = rendered.clone();
                }
                self.all.push_str(&format!("{}={rendered} ", field.name()));
            }
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        self.0.lock().unwrap().push((fields.message, fields.all));
    }
}

/// Poll `condition` until it holds, failing the test after a deadline.
async fn wait_until(what: &str, condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for: {what}"));
}

// spec: inference-warmth/asr-warmup-transcribes-and-discards
#[tokio::test(flavor = "current_thread")]
async fn warm_tick_submits_embedded_wav_discards_transcript_and_first_real_call_is_warm() {
    let logs = LogCapture::default();
    let _guard = {
        use tracing_subscriber::layer::SubscriberExt;
        tracing::subscriber::set_default(tracing_subscriber::registry().with(logs.clone()))
    };

    let stub = RecordingAsr::default();
    let seen = stub.seen.clone();
    let (asr_url, accepts) = start_asr(stub).await;
    let voice_cfg = start_ollama().await;
    // One AsrClient shared by the warm loop and user turns, as run_server
    // shares `state.asr`.
    let asr = Arc::new(AsrClient::new(asr_url).expect("ASR URL parses"));

    // WHEN an ASR warm is triggered: the loop's first tick fires at once; the
    // long interval keeps it to that one tick.
    let handle = tokio::spawn(warm_inference_services(
        voice_cfg,
        asr.clone(),
        Duration::from_secs(600),
        None,
    ));
    wait_until("the startup tick to finish the ASR warm", || {
        logs.has_message("ASR warmup complete")
    })
    .await;
    handle.abort();

    // THEN the orchestrator submitted the small embedded WAV to Transcribe.
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "the warm tick should issue exactly one Transcribe");
        let wav = &seen[0];
        assert_eq!(wav, &warmup_wav(), "the warm should send the embedded WAV");
        assert!(wav.len() <= 64 * 1024, "warm WAV should be small, was {} bytes", wav.len());
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert!(wav.len() > 44, "warm WAV should carry audio samples past the header");
    }

    // AND the returned transcript is discarded: nothing the orchestrator
    // logged carries it.
    let leaked = logs.mentioning(WARM_TRANSCRIPT);
    assert!(leaked.is_empty(), "warm transcript was kept, not discarded: {leaked:?}");

    // AND the first real transcription is warm: it is the server's second
    // Transcribe (first-call cost already paid) and rides the connection
    // the warm opened.
    let real = asr
        .transcribe(&warmup_wav(), "user-turn-1", 5_000)
        .await
        .expect("real transcription is served");
    assert_eq!(real.transcript, "play radio four");
    assert_eq!(seen.lock().unwrap().len(), 2, "real call should be the server's second Transcribe");
    assert_eq!(accepts.load(Ordering::SeqCst), 1, "real call should reuse the warmed connection");
}
