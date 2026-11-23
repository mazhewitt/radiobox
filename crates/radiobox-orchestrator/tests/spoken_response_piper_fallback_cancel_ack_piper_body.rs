//! Piper-fallback prose cancels the satellite's deferred ack, fire-and-forget,
//! and still hands Piper the original text: for `dispatch_confirmation`, for
//! `speak_error`, and when `/cancel-ack` itself fails.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::confirmation::{dispatch_confirmation, speak_error};
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const PROSE: &str = "Mr Green collection is next Saturday, the 30th of May.";

#[derive(Default)]
struct Calls {
    cancel_ack: usize,
    play_canned: Vec<String>,
    piper_bodies: Vec<Value>,
    cancel_seen_by_piper: Vec<bool>,
}

type Shared = Arc<Mutex<Calls>>;

async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// Satellite whose `/cancel-ack` records the call and then either never
/// answers (`hang`) or answers 500. `/play-canned/:id` is recorded too.
async fn spawn_satellite(calls: Shared, hang: bool) -> String {
    let canned = calls.clone();
    let router = Router::new()
        .route(
            "/cancel-ack",
            post(move || {
                let calls = calls.clone();
                async move {
                    calls.lock().unwrap().cancel_ack += 1;
                    if hang {
                        std::future::pending::<()>().await;
                    }
                    (StatusCode::INTERNAL_SERVER_ERROR, "boom")
                }
            }),
        )
        .route(
            "/play-canned/:id",
            post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let calls = canned.clone();
                async move {
                    calls.lock().unwrap().play_canned.push(id);
                    StatusCode::ACCEPTED
                }
            }),
        );
    spawn(router).await
}

/// Piper stub: records the request body and whether the satellite had
/// already received `/cancel-ack` (waiting for it against a bounded deadline,
/// so ordering does not depend on scheduling luck).
async fn spawn_piper(calls: Shared) -> String {
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let calls = calls.clone();
            async move {
                let deadline = Instant::now() + Duration::from_secs(5);
                let seen = loop {
                    if calls.lock().unwrap().cancel_ack > 0 {
                        break true;
                    }
                    if Instant::now() >= deadline {
                        break false;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                };
                let mut guard = calls.lock().unwrap();
                guard.piper_bodies.push(body);
                guard.cancel_seen_by_piper.push(seen);
                Json(json!({
                    "success": true,
                    "duration_ms": 1234,
                    "audio_out": "default",
                    "voice": "en_GB-northern_english_male-medium",
                    "chars": 18,
                }))
            }
        }),
    );
    spawn(router).await
}

async fn state_with(hang_cancel: bool) -> (Arc<ServerState>, Shared) {
    let calls: Shared = Arc::default();
    let satellite_url = spawn_satellite(calls.clone(), hang_cancel).await;
    let tts_url = spawn_piper(calls.clone()).await;
    let cfg = Config {
        dry_run: false,
        tts_enabled: true,
        tts_url,
        tts_timeout_secs: 5,
        satellite_url,
        ..Config::test_default()
    };
    (ServerState::new(cfg).unwrap(), calls)
}

/// The Piper side of every scenario: exactly one `/speak` carrying the
/// original text, after the cancel reached the satellite, and no
/// `/play-canned` on the way.
fn assert_piper_spoke_original_after_cancel(calls: &Shared, text: &str) {
    let snap = calls.lock().unwrap();
    assert_eq!(snap.cancel_ack, 1, "expected exactly one POST /cancel-ack");
    assert!(snap.play_canned.is_empty(), "no /play-canned expected: {:?}", snap.play_canned);
    assert_eq!(snap.piper_bodies.len(), 1, "expected exactly one Piper /speak");
    assert_eq!(snap.piper_bodies[0]["text"], json!(text), "Piper must get the original text");
    assert_eq!(snap.cancel_seen_by_piper, vec![true], "cancel-ack must be issued before Piper speaks");
}

fn assert_piper_diagnostic(diag: &radiobox_orchestrator::tts::TtsDiagnostic) {
    assert!(diag.attempted && diag.success, "diagnostic must be Piper's success: {diag:?}");
    assert_eq!(diag.voice.as_deref(), Some("en_GB-northern_english_male-medium"));
    assert!(diag.error.is_none(), "no error in the diagnostic: {diag:?}");
}

// spec: spoken-response/piper-fallback-issues-cancel-ack-before-speaking
#[tokio::test]
async fn piper_fallback_cancels_ack_without_waiting_and_speaks_original_text() {
    // /cancel-ack never answers (the satellite client gives up after 5 s):
    // returning well inside that proves Piper did not wait for it.
    let (state, calls) = state_with(true).await;
    let diag = tokio::time::timeout(Duration::from_secs(3), dispatch_confirmation(&state, PROSE))
        .await
        .expect("dispatch_confirmation must not wait for the cancel response")
        .expect("Piper diagnostic");
    assert_piper_diagnostic(&diag);
    assert_piper_spoke_original_after_cancel(&calls, PROSE);
}

// spec: spoken-response/error-prose-path-also-issues-cancel-ack
#[tokio::test]
async fn speak_error_cancels_ack_without_waiting_and_speaks_original_text() {
    let text = "Sorry, I couldn't reach the radio.";
    let (state, calls) = state_with(true).await;
    let diag = tokio::time::timeout(Duration::from_secs(3), speak_error(&state, text))
        .await
        .expect("speak_error must not wait for the cancel response")
        .expect("Piper diagnostic");
    assert_piper_diagnostic(&diag);
    assert_piper_spoke_original_after_cancel(&calls, text);
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

// spec: spoken-response/cancel-ack-transport-failure-does-not-affect-piper-outcome
#[tokio::test]
async fn cancel_ack_500_logs_warn_and_leaves_piper_outcome_untouched() {
    // Current-thread runtime: the detached cancel task runs on this thread,
    // so the thread-local subscriber sees its WARN.
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let (state, calls) = state_with(false).await;
    let diag = dispatch_confirmation(&state, PROSE).await.expect("Piper diagnostic");
    assert_piper_diagnostic(&diag);
    assert_piper_spoke_original_after_cancel(&calls, PROSE);

    let deadline = Instant::now() + Duration::from_secs(5);
    let line = loop {
        let logs = capture.text();
        if let Some(line) = logs.lines().find(|l| l.contains("ack.cancel_failed")) {
            break line.to_string();
        }
        assert!(Instant::now() < deadline, "no ack.cancel_failed log; got:\n{logs}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert!(line.contains("WARN"), "ack.cancel_failed must be WARN: {line}");
    assert!(line.contains("error="), "ack.cancel_failed must carry the underlying error: {line}");
}
