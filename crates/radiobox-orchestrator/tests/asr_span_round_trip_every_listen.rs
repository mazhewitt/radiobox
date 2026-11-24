//! `voice.asr` span on every `/listen`: one span per request, `dur_ms` covers
//! the gRPC round-trip (the stub ASR holds each call for a known delay),
//! `attrs.transcript_len` is a character count, and `attrs` carries neither
//! the transcript text nor the uploaded audio.
//!
//! Uses an explicit current_thread runtime because the span capture hook is
//! thread-local; the handler must run on the capturing thread.
//! thread-local; the handler must run on the capturing thread.
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// Char count (12) differs from byte count (16).
const TRANSCRIPT: &str = "café ☕ naïve";

/// How long the stub ASR holds each call before answering.
const ROUND_TRIP_MS: u64 = 250;

/// Marker bytes inside the uploaded WAV; must never reach span attrs.
const AUDIO_MARKER: &str = "AUDIOMARKERxyzzy";

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        tokio::time::sleep(std::time::Duration::from_millis(ROUND_TRIP_MS)).await;
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: TRANSCRIPT.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
            .serve_with_incoming(incoming)
            .await
            .expect("serve");
    });
    format!("http://{addr}")
}

fn listen_request() -> axum::http::Request<axum::body::Body> {
    let boundary = "asr-rt-boundary";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF{AUDIO_MARKER}WAVE\r\n--{boundary}--\r\n"
    );
    axum::http::Request::builder()
        .method("POST")
        .uri("/listen")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body))
        .expect("listen request")
}

// spec: latency-observability/asr-span-emitted-on-every-listen
#[test]
fn voice_asr_span_emitted_per_listen_with_round_trip_duration_and_no_content() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let asr_url = rt.block_on(spawn_asr_stub());

    let cfg = Config {
        asr_url,
        asr_timeout_ms: 5000,
        timer_state_path: std::env::temp_dir().join("radiobox-test-asr-span-rt-timer.json"),
        ..Config::test_default()
    };
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    rt.block_on(async {
        for _ in 0..2 {
            let _ = app.clone().oneshot(listen_request()).await.expect("response");
        }
    });
    let spans: Vec<Value> = test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();

    let asr: Vec<&Value> = spans.iter().filter(|s| s["stage"] == "voice.asr").collect();
    assert_eq!(asr.len(), 2, "one voice.asr span per /listen; got {spans:?}");

    for span in asr {
        let dur = span["dur_ms"]
            .as_i64()
            .unwrap_or_else(|| panic!("dur_ms missing: {span}"));
        assert!(
            dur >= ROUND_TRIP_MS as i64,
            "dur_ms must cover the gRPC round-trip ({ROUND_TRIP_MS} ms); span = {span}"
        );
        assert_eq!(
            span["attrs"]["transcript_len"].as_i64(),
            Some(TRANSCRIPT.chars().count() as i64),
            "transcript_len must be an integer character count; span = {span}"
        );
        let attrs = span["attrs"].to_string();
        assert!(
            !attrs.contains("café") && !attrs.contains("na\\u00efve") && !attrs.contains("naïve"),
            "attrs must not carry the transcript text: {attrs}"
        );
        assert!(
            !attrs.contains(AUDIO_MARKER) && !attrs.contains("RIFF"),
            "attrs must not carry user audio: {attrs}"
        );
    }
}
