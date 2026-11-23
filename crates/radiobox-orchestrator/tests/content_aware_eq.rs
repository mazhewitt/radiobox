//! content-aware-eq: the A10 EQ switch as seen from the play path and on the
//! wire — EQOn strictly before EQLoad, configured preset names sent verbatim,
//! a real music play landing the music preset, and an unreachable speaker
//! leaving the play turn untouched (answered without waiting on the speaker,
//! warned, then retried on the next play).
//!
//! `test_config()` keeps `dry_run` on, so `resolve::play` answers without a
//! resolver and `get_effective_zone` reports the kitchen zone.

mod http_common;

use std::sync::{Arc, Mutex, OnceLock};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use http_common::test_config;
use radiobox_orchestrator::eq::{apply_eq, EqConfig, EqProfile};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

// ── tracing capture (same shape as a10_reachability_health.rs) ──────────────

#[derive(Clone)]
struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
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

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
    type Writer = CaptureWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn log_capture() -> Arc<Mutex<Vec<u8>>> {
    static CAPTURE: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();
    CAPTURE
        .get_or_init(|| {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let subscriber = tracing_subscriber::fmt()
                .with_writer(CaptureWriter(buf.clone()))
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .finish();
            let _ = tracing::subscriber::set_global_default(subscriber);
            buf
        })
        .clone()
}

fn captured_logs() -> String {
    let buf = log_capture();
    let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
    String::from_utf8_lossy(&guard).into_owned()
}

// ── helpers ─────────────────────────────────────────────────────────────────

/// A speaker that answers every `/httpapi.asp` command with OK.
async fn ok_speaker() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"OK\"}"))
        .mount(&server)
        .await;
    server
}

fn host_of(server: &MockServer) -> String {
    server.uri().trim_start_matches("http://").to_string()
}

/// The decoded `command` values the speaker received, in arrival order.
async fn commands(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/httpapi.asp")
        .filter_map(|r| {
            r.url
                .query_pairs()
                .find(|(k, _)| k == "command")
                .map(|(_, v)| v.into_owned())
        })
        .collect()
}

/// `apply_content_eq` is fire-and-forget, so poll the wire against a deadline.
async fn wait_for_commands(server: &MockServer, want: usize) -> Vec<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let seen = commands(server).await;
        if seen.len() >= want || std::time::Instant::now() > deadline {
            return seen;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

fn eq_cfg(host: String) -> EqConfig {
    EqConfig {
        enabled: true,
        host,
        ..EqConfig::default()
    }
}

fn state_with_eq(host: String) -> Arc<ServerState> {
    state_with_eq_timeout(host, std::time::Duration::from_millis(500))
}

fn state_with_eq_timeout(host: String, timeout: std::time::Duration) -> Arc<ServerState> {
    let mut cfg = test_config();
    cfg.subsystems.eq.enabled = true;
    cfg.subsystems.eq.host = host;
    cfg.subsystems.eq.timeout = timeout;
    ServerState::new(cfg).expect("server state")
}

async fn play_live_radio(state: &Arc<ServerState>, station: &str) -> (StatusCode, Value) {
    let body = json!({ "station": station, "heard_text": format!("play {station}") });
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/play_live_radio")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&bytes).expect("json"))
}

async fn health_json(state: &Arc<ServerState>) -> Value {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

async fn wait_for_failures(state: &Arc<ServerState>, want: u64) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let json = health_json(state).await;
        if json["a10"]["consecutive_failures"].as_u64() == Some(want)
            || std::time::Instant::now() > deadline
        {
            return json;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A speaker whose control endpoint never answers: it accepts TCP connections
/// and holds them open without ever replying, so every EQ attempt runs until
/// the configured timeout. Returns the `host:port` to configure.
async fn silent_speaker() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    addr.to_string()
}

// ── tests ───────────────────────────────────────────────────────────────────

// spec: content-aware-eq/applying-a-profile-enables-eq-then-loads-the-preset
#[tokio::test]
async fn speech_profile_sends_eqon_then_eqload_spoken_word_in_that_order() {
    let server = ok_speaker().await;
    let ok = apply_eq(&eq_cfg(host_of(&server)), EqProfile::Voice).await;
    assert!(ok, "apply should succeed against an answering speaker");

    assert_eq!(
        commands(&server).await,
        vec!["EQOn".to_string(), "EQLoad:Spoken Word".to_string()],
        "EQOn must reach /httpapi.asp before EQLoad:Spoken Word"
    );
}

// spec: content-aware-eq/configured-presets-are-used-verbatim
#[tokio::test]
async fn configured_music_and_speech_presets_are_sent_verbatim() {
    let server = ok_speaker().await;
    let cfg = EqConfig {
        music_preset: "Bass & Treble Boost".to_string(),
        voice_preset: "my Talk preset".to_string(),
        ..eq_cfg(host_of(&server))
    };

    assert!(apply_eq(&cfg, EqProfile::Music).await);
    assert!(apply_eq(&cfg, EqProfile::Voice).await);

    let loads: Vec<String> = commands(&server)
        .await
        .into_iter()
        .filter(|c| c.starts_with("EQLoad:"))
        .collect();
    assert_eq!(
        loads,
        vec![
            "EQLoad:Bass & Treble Boost".to_string(),
            "EQLoad:my Talk preset".to_string(),
        ],
        "music play loads the configured music name, speech play the configured speech name"
    );
}

// spec: content-aware-eq/playing-a-music-station-selects-the-music-preset
#[tokio::test]
async fn playing_radio_one_in_the_kitchen_loads_the_default_music_preset() {
    let server = ok_speaker().await;
    let state = state_with_eq(host_of(&server));

    let (status, body) = play_live_radio(&state, "radio 1").await;
    assert_eq!(status, StatusCode::OK, "play succeeds: {body}");
    assert_eq!(body["ok"], Value::Bool(true));

    let seen = wait_for_commands(&server, 2).await;
    assert_eq!(
        seen,
        vec!["EQOn".to_string(), "EQLoad:Dance".to_string()],
        "a Radio 1 play in the kitchen zone switches the A10 to the music preset"
    );
}

// spec: content-aware-eq/unreachable-speaker-does-not-break-playback
#[tokio::test]
async fn unreachable_speaker_leaves_the_play_turn_intact_warns_and_retries_next_play() {
    log_capture();
    let host = silent_speaker().await;
    let state = state_with_eq_timeout(host.clone(), std::time::Duration::from_secs(1));

    let (status, body) = play_live_radio(&state, "radio 4").await;
    assert_eq!(status, StatusCode::OK, "play turn completes: {body}");
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    // The play answered while the EQ attempt was still hanging on the speaker:
    // no attempt has been recorded yet, so the turn did not wait on the A10.
    let at_reply = health_json(&state).await;
    assert_eq!(
        at_reply["a10"]["consecutive_failures"],
        json!(0),
        "the play turn must not wait for the EQ attempt: {at_reply}"
    );

    let after_first = wait_for_failures(&state, 1).await;
    assert_eq!(after_first["a10"]["consecutive_failures"], json!(1));

    let warned = captured_logs()
        .lines()
        .any(|l| l.contains("WARN") && l.contains("A10 unreachable on https and http") && l.contains(&host));
    assert!(warned, "per-attempt failure logged at warning level:\n{}", captured_logs());

    // The next play retries the EQ application (a second real attempt).
    let (status, body) = play_live_radio(&state, "radio 4").await;
    assert_eq!(status, StatusCode::OK, "second play completes: {body}");
    let after_second = wait_for_failures(&state, 2).await;
    assert_eq!(
        after_second["a10"]["consecutive_failures"],
        json!(2),
        "the next play retried the EQ apply"
    );
}
