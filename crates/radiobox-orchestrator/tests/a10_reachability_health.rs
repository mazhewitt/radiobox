//! `.scratch/a10-eq-rearm-after-power-cycle` (decision 2026-09-20): a
//! persistently unreachable A10 must SURFACE. The July outage emitted a
//! per-call "A10 unreachable" WARN on every play and nobody saw it, so the
//! signal is now (a) ONE throttled WARN once the failures reach the
//! threshold and (b) an `a10` block on `/health` driven by the same counter.
//!
//! The block is informational only: `/health` drives Quadlet
//! `HealthOnFailure=kill`, and the A10 is a best-effort cosmetic device —
//! an unreachable speaker must never restart the orchestrator.

mod http_common;

use std::sync::{Arc, Mutex, OnceLock};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use http_common::{spawn_server, test_config};
use radiobox_orchestrator::eq::EqProfile;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

// ── tracing capture (same shape as level4_http_e2e.rs) ──────────────────────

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
                .with_max_level(tracing::Level::INFO)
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

/// Count of the throttled "unreachable for N consecutive plays" warnings that
/// mention `host` — the host is the mock's unique port, so parallel tests in
/// this binary can't see each other's lines.
fn throttled_warns_for(host: &str) -> usize {
    captured_logs()
        .lines()
        .filter(|l| l.contains("A10 unreachable for") && l.contains(host))
        .count()
}

// ── helpers ─────────────────────────────────────────────────────────────────

async fn health_json(state: &Arc<ServerState>) -> (StatusCode, Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&body).expect("json"))
}

/// `apply_content_eq` is fire-and-forget (spawned task), so poll `/health`
/// until the counter settles instead of racing a fixed sleep.
async fn wait_for_failures(state: &Arc<ServerState>, want: u64) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (_, json) = health_json(state).await;
        let seen = json["a10"]["consecutive_failures"].as_u64();
        if seen == Some(want) || std::time::Instant::now() > deadline {
            return json;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

fn state_with_a10(host: &str, threshold: &str) -> Arc<ServerState> {
    let mut cfg = test_config();
    cfg.subsystems.eq.enabled = true;
    cfg.subsystems.eq.host = host.to_string();
    cfg.subsystems.eq.unreachable_plays = threshold.parse().expect("threshold");
    cfg.subsystems.eq.timeout = std::time::Duration::from_millis(500);
    ServerState::new(cfg).expect("server state")
}

async fn mount_ok(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "EQOn"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"OK\"}"))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "EQLoad:Spoken Word"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"OK\"}"))
        .mount(server)
        .await;
}

// ── tests ───────────────────────────────────────────────────────────────────

// spec: content-aware-eq/before-the-first-attempt-the-speaker-reads-as-reachable
#[tokio::test]
async fn health_reports_a10_unknown_as_reachable_before_any_attempt() {
    let state = ServerState::new(test_config()).expect("server state");
    let (status, json) = health_json(&state).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["a10"]["reachable"],
        json!(true),
        "unknown != unreachable"
    );
    assert_eq!(json["a10"]["consecutive_failures"], json!(0));
    assert_eq!(json["a10"]["last_ok_at"], Value::Null);
    assert_eq!(json["a10"]["last_error"], Value::Null);
}

// spec: content-aware-eq/a-successful-apply-resets-the-signal
// spec: content-aware-eq/three-consecutive-failures-mark-the-speaker-unreachable-with-one-warning
#[tokio::test]
async fn consecutive_failures_flip_a10_unreachable_warn_once_and_a_success_resets() {
    let _capture = log_capture();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let host = server.uri().trim_start_matches("http://").to_string();
    let state = state_with_a10(&host, "3");

    // Two failures: below the threshold, still "reachable", no warn yet.
    for want in 1..=2 {
        state.apply_content_eq(EqProfile::Voice).await;
        let json = wait_for_failures(&state, want).await;
        assert_eq!(json["a10"]["consecutive_failures"], json!(want));
        assert_eq!(json["a10"]["reachable"], json!(true), "below threshold");
    }
    assert_eq!(throttled_warns_for(&host), 0, "no warn below the threshold");

    // Third failure hits the threshold: unreachable + exactly one WARN.
    state.apply_content_eq(EqProfile::Voice).await;
    let json = wait_for_failures(&state, 3).await;
    assert_eq!(json["a10"]["consecutive_failures"], json!(3));
    assert_eq!(json["a10"]["reachable"], json!(false));
    assert!(
        json["a10"]["last_error"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "last_error must say why, got {:?}",
        json["a10"]["last_error"]
    );
    assert_eq!(throttled_warns_for(&host), 1, "exactly one warn at N");

    // A fourth failure keeps counting but must NOT warn again (throttle).
    state.apply_content_eq(EqProfile::Voice).await;
    let json = wait_for_failures(&state, 4).await;
    assert_eq!(json["a10"]["consecutive_failures"], json!(4));
    assert_eq!(json["a10"]["reachable"], json!(false));
    assert_eq!(
        throttled_warns_for(&host),
        1,
        "the warn is throttled: still exactly one after N+1 failures"
    );

    // An unreachable A10 must never flip the overall /health response.
    let (status, _) = health_json(&state).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the A10 is a best-effort cosmetic device — it must not fail /health"
    );

    // Now the A10 answers again: the next play resets the counter.
    server.reset().await;
    mount_ok(&server).await;
    state.apply_content_eq(EqProfile::Voice).await;
    let json = wait_for_failures(&state, 0).await;
    assert_eq!(json["a10"]["consecutive_failures"], json!(0));
    assert_eq!(json["a10"]["reachable"], json!(true));
    assert!(
        json["a10"]["last_ok_at"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "a success must stamp last_ok_at, got {:?}",
        json["a10"]["last_ok_at"]
    );
    assert_eq!(
        json["a10"]["last_error"],
        Value::Null,
        "a success must clear last_error"
    );
    let reachable_again = captured_logs()
        .lines()
        .filter(|l| l.contains("A10 reachable again"))
        .count();
    assert_eq!(
        reachable_again, 1,
        "the end of a marked outage logs exactly one informational line"
    );

    // The success reset the signal fully: a later outage is a NEW outage,
    // so it warns again. Land one more success first (its last_ok_at stamp
    // changes once recorded) so no apply task is still in flight.
    let first_ok = json["a10"]["last_ok_at"].clone();
    state.apply_content_eq(EqProfile::Voice).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (_, json) = health_json(&state).await;
        if json["a10"]["last_ok_at"] != first_ok || std::time::Instant::now() > deadline {
            assert_ne!(json["a10"]["last_ok_at"], first_ok, "second success landed");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    server.reset().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    for want in 1..=3 {
        state.apply_content_eq(EqProfile::Voice).await;
        let json = wait_for_failures(&state, want).await;
        assert_eq!(json["a10"]["consecutive_failures"], json!(want));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while throttled_warns_for(&host) < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        throttled_warns_for(&host),
        2,
        "a success re-arms the throttle: the next outage warns once more"
    );
}

// spec: content-aware-eq/a-skipped-apply-is-not-evidence
#[tokio::test]
async fn living_room_zone_sends_no_eq_commands_and_never_records_a_failure() {
    // The critic's noted gap: the spec's living_room scenario was unverified.
    // The A10 is silent when content is on the living-room AirPlay sink, so
    // the EQ command is skipped — and a skipped play is NOT evidence of
    // unreachability, so the counter must stay untouched.
    let a10 = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&a10)
        .await;
    let host = a10.uri().trim_start_matches("http://").to_string();

    let resolver = spawn_server(Router::new().route(
        "/output/zone",
        get(|| async { Json(json!({"active": true, "zone": "living_room"})) }),
    ))
    .await;

    let state = {
        let mut cfg = test_config();
        cfg.subsystems.eq.enabled = true;
        cfg.subsystems.eq.host = host.clone();
        cfg.dry_run = false; // dry_run short-circuits the zone read to kitchen
        cfg.resolver_url = resolver.base_url.clone();
        ServerState::new(cfg).expect("server state")
    };

    state.apply_content_eq(EqProfile::Music).await;
    // Give the spawned task room to read the zone and (wrongly) send.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    let sent = a10.received_requests().await.map(|r| r.len()).unwrap_or(0);
    assert_eq!(sent, 0, "living_room must send ZERO A10 EQ commands");

    let (_, json) = health_json(&state).await;
    assert_eq!(
        json["a10"]["consecutive_failures"],
        json!(0),
        "a zone skip is not an attempt and must not count as a failure"
    );
    assert_eq!(json["a10"]["reachable"], json!(true));
}

fn state_with_eq(enabled: bool, host: &str) -> Arc<ServerState> {
    let mut cfg = test_config();
    cfg.subsystems.eq.enabled = enabled;
    cfg.subsystems.eq.host = host.to_string();
    ServerState::new(cfg).expect("server state")
}

/// Drive a real play through the MCP tool surface (the same
/// `execute_resolve_and_play` tail the voice path uses). `test_config` is
/// dry_run, so the resolver play succeeds without audio and the effective
/// zone reads as kitchen.
async fn play_live_radio(state: &Arc<ServerState>, station: &str) -> (StatusCode, Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/play_live_radio")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "station": station, "heard_text": format!("play {station}") })
                        .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&body).expect("json"))
}

fn a10_commands(requests: &[wiremock::Request]) -> Vec<String> {
    requests
        .iter()
        .filter_map(|r| {
            r.url
                .query_pairs()
                .find(|(k, _)| k == "command")
                .map(|(_, v)| v.into_owned())
        })
        .collect()
}

// spec: content-aware-eq/disabled-or-host-less-configuration-is-a-no-op
#[tokio::test]
async fn disabled_or_host_less_eq_config_sends_nothing_and_plays_normally() {
    let a10 = MockServer::start().await;
    mount_ok(&a10).await;
    let host = a10.uri().trim_start_matches("http://").to_string();

    // Disabled with a host, and enabled with no host: both are inactive.
    let states = [state_with_eq(false, &host), state_with_eq(true, "")];
    for state in &states {
        // A music play and a speech play: neither may touch the speaker.
        for station in ["Radio 1", "Radio 4"] {
            let (status, body) = play_live_radio(state, station).await;
            assert_eq!(status, StatusCode::OK, "{station} must play: {body}");
            assert_eq!(body["ok"], json!(true), "{station} must play: {body}");
            assert_eq!(body["tool"], json!("play_live_radio"));
            assert_eq!(body["result"]["state"], json!("playing"));
        }
    }

    // Proving absence: watch for a send (disabled) or a recorded attempt
    // (host-less, where no request can reach the mock) over a bounded window.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        let sent = a10.received_requests().await.map(|r| r.len()).unwrap_or(0);
        assert_eq!(sent, 0, "an inactive EQ config must send no A10 command");
        for state in &states {
            let (status, json) = health_json(state).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(json["a10"]["consecutive_failures"], json!(0));
            assert_eq!(json["a10"]["last_error"], Value::Null);
            assert_eq!(json["a10"]["last_ok_at"], Value::Null);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

// spec: content-aware-eq/playing-a-speech-station-selects-the-speech-preset
#[tokio::test]
async fn radio_4_play_in_kitchen_zone_loads_the_spoken_word_preset() {
    let a10 = MockServer::start().await;
    mount_ok(&a10).await;
    let host = a10.uri().trim_start_matches("http://").to_string();
    // test_config is dry_run: the effective zone reads as kitchen.
    let state = state_with_eq(true, &host);

    let (status, body) = play_live_radio(&state, "Radio 4").await;
    assert_eq!(status, StatusCode::OK, "the play must succeed: {body}");
    assert_eq!(body["ok"], json!(true), "the play must succeed: {body}");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let commands = loop {
        let commands = a10_commands(&a10.received_requests().await.unwrap_or_default());
        if commands.len() >= 2 || std::time::Instant::now() > deadline {
            break commands;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        commands,
        vec!["EQOn".to_string(), "EQLoad:Spoken Word".to_string()],
        "a Radio 4 play in the kitchen zone switches the A10 to Spoken Word"
    );
}
