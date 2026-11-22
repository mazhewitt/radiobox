//! `voice.asr` span: `attrs.transcript_len` is a CHARACTER count, not a byte
//! count, and the transcript text never appears in `attrs`.
//!
//! Uses an explicit current_thread runtime because the span capture hook is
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

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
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
    let boundary = "asr-len-boundary";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n--{boundary}--\r\n"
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
fn voice_asr_span_transcript_len_counts_characters_not_bytes() {
    assert_ne!(TRANSCRIPT.len(), TRANSCRIPT.chars().count());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let asr_url = rt.block_on(spawn_asr_stub());

    let cfg = Config {
        asr_url,
        asr_timeout_ms: 2000,
        timer_state_path: std::env::temp_dir().join("radiobox-test-asr-span-len-timer.json"),
        ..Config::test_default()
    };
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    let _ = rt.block_on(async { app.oneshot(listen_request()).await.expect("response") });
    let spans: Vec<Value> = test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();

    let asr = spans
        .iter()
        .find(|s| s["stage"] == "voice.asr")
        .unwrap_or_else(|| panic!("voice.asr span missing; got {spans:?}"));

    assert_eq!(
        asr["attrs"]["transcript_len"].as_i64(),
        Some(TRANSCRIPT.chars().count() as i64),
        "transcript_len must be a character count; span = {asr}"
    );
    let attrs = asr["attrs"].to_string();
    assert!(
        !attrs.contains("café") && !attrs.contains("naïve") && !attrs.contains("na\\u00efve"),
        "attrs must not carry the transcript text: {attrs}"
    );
}
