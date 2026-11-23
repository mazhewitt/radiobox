//! activations-buffer: an oversized WAV on `/listen` writes no record, logs
//! an `info` line naming the byte count and turn id, and leaves the `/listen`
//! response unchanged from a normal turn.
//!
//! ONE test on purpose: it installs a process-global capturing subscriber
//! (tracing caches callsite interest process-wide; see
//! a10_gate_nudge_turn_id.rs).

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::to_bytes;
use axum::http::HeaderValue;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use uuid::Uuid;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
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

fn dir_is_empty(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).map(|mut rd| rd.next().is_none()).unwrap_or(true)
}

fn app_with(max_wav_bytes: usize, dir: &std::path::Path) -> axum::Router {
    let mut cfg = test_config();
    cfg.activations_enabled = true;
    cfg.activations_dir = dir.to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = max_wav_bytes;
    router(ServerState::new(cfg).expect("server state"))
}

/// Drive one `/listen` turn with a `wav_len`-byte WAV; return (status, body).
async fn listen_once(app: &axum::Router, wav_len: usize, turn_id: Uuid) -> (u16, Value) {
    let app = app.clone();
    let wav = pcm16k_wav(wav_len);
    let mut req = multipart_listen_request_bytes(
        "radiobox-oversized-bound",
        &wav,
        Some("wakeword"),
        None,
        None,
        None,
    );
    req.headers_mut().insert(
        radiobox_common::TURN_ID_HEADER,
        HeaderValue::from_str(&turn_id.to_string()).unwrap(),
    );
    let resp = app.oneshot(req).await.expect("listen response");
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.expect("body");
    (status, serde_json::from_slice(&bytes).expect("json body"))
}

// spec: activations-buffer/oversized-wav-is-silently-skipped
#[tokio::test]
async fn oversized_wav_skips_record_logs_bytes_and_turn_id_and_keeps_response() {
    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("the only subscriber in this binary");

    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 60, "heard_text": "set a one minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    // Normal turn: same request, cap large enough to persist.
    let normal_dir = tempfile::TempDir::new().unwrap();
    let normal_turn = Uuid::new_v4();
    let normal_app = app_with(1_000_000, normal_dir.path());
    let (normal_status, normal_body) = listen_once(&normal_app, 500_000, normal_turn).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while dir_is_empty(normal_dir.path()) {
        assert!(Instant::now() < deadline, "normal turn must persist a record");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Oversized turn: 500 000 bytes vs max 400 000.
    let big_dir = tempfile::TempDir::new().unwrap();
    let big_turn = Uuid::new_v4();
    let big_app = app_with(400_000, big_dir.path());
    let (big_status, big_body) = listen_once(&big_app, 500_000, big_turn).await;
    // Positive signal for the writer: a small follow-up turn through the same
    // writer. Once its record lands, any write the oversized turn spawned
    // (spawned earlier, on this single-threaded runtime) has landed too.
    let follow_turn = Uuid::new_v4();
    listen_once(&big_app, 1_000, follow_turn).await;
    let follow_json = |dir: &std::path::Path| {
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
                    .filter_map(|e| std::fs::read(e.path()).ok())
                    .filter_map(|b| serde_json::from_slice::<Value>(&b).ok())
                    .map(|v| v["turn_id"].as_str().unwrap_or("").to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !follow_json(big_dir.path()).contains(&follow_turn.to_string()) {
        assert!(Instant::now() < deadline, "follow-up turn must persist a record");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Let any other in-flight spawned writes finish their tmp→final renames.
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }

    // AND the log line names the dropped byte count and the turn id.
    let deadline = Instant::now() + Duration::from_secs(10);
    let line = loop {
        if let Some(l) = logs
            .text()
            .lines()
            .find(|l| l.contains("dropping oversized WAV") && l.contains(&big_turn.to_string()))
        {
            break l.to_string();
        }
        assert!(Instant::now() < deadline, "no oversized-WAV log line:\n{}", logs.text());
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(line.contains("INFO"), "must be info level: {line}");
    assert!(line.contains("wav_bytes=500000"), "must name the byte count: {line}");

    // THEN no .wav and no .json for that turn: the only record in the dir is
    // the follow-up's one stem (one .wav + one .json).
    let names: Vec<String> = std::fs::read_dir(big_dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "only the follow-up's pair may exist: {names:?}");
    assert_eq!(
        follow_json(big_dir.path()),
        vec![follow_turn.to_string()],
        "oversized turn must write no .json"
    );

    // AND the /listen response is unchanged from a normal turn.
    assert_eq!(big_status, normal_status);
    // timer_id is a fresh UUID per turn; everything else must match exactly.
    let strip = |mut v: Value| {
        assert!(v["result"]["timer_id"].is_string(), "timer turn: {v}");
        v["result"]["timer_id"] = Value::Null;
        v
    };
    assert_eq!(strip(big_body), strip(normal_body));
}
