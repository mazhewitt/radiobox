//! whatsapp-control: the inbound webhook's drop paths (dedup hit, control
//! group unset) and the prose-reply send failure, driven through
//! `POST /whatsapp/inbound` with wiremock stand-ins for the bridge, the
//! resolver and the satellite, asserting the debug / warn log lines.
//!
//! These tests live in their own binary with a process-global subscriber on
//! purpose. tracing caches, process-wide, whether each log callsite is
//! enabled, and a thread-scoped capturing subscriber loses the line when
//! another test thread reaches the same callsite first (the lib tests in
//! `whatsapp_inbound_tests.rs` hit these callsites too). A global subscriber
//! sees every thread, so the tests here only separate their lines by a
//! `message_id` no other test uses.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const POLL_BUDGET: Duration = Duration::from_secs(5);
const QUIESCE_BUDGET: Duration = Duration::from_millis(300);
const CONTROL_JID: &str = "allowed@g.us";

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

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

/// The binary's one global subscriber, installed by whichever test runs first.
fn logs() -> &'static Capture {
    static LOGS: OnceLock<Capture> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .finish();
        tracing::subscriber::set_global_default(subscriber)
            .expect("the only subscriber in this binary");
        logs
    })
}

/// Captured lines at `level` with `kind` and `message_id` (and `reason`, if given).
fn log_lines(level: &str, kind: &str, reason: Option<&str>, message_id: &str) -> Vec<String> {
    let out = String::from_utf8_lossy(&logs().0.lock().unwrap()).to_string();
    let has = |line: &str, key: &str, value: &str| {
        line.contains(&format!("{key}=\"{value}\"")) || line.contains(&format!("{key}={value} "))
            || line.ends_with(&format!("{key}={value}"))
    };
    out.lines()
        .filter(|l| l.contains(level))
        .filter(|l| has(l, "kind", kind))
        .filter(|l| has(l, "message_id", message_id))
        .filter(|l| reason.map_or(true, |r| has(l, "reason", r)))
        .map(str::to_string)
        .collect()
}

fn all_logs() -> String {
    String::from_utf8_lossy(&logs().0.lock().unwrap()).to_string()
}

/// Bridge stand-in: `/api/react` succeeds, `/api/send` answers `send_status`.
async fn spawn_bridge(send_status: u16) -> MockServer {
    let bridge = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/react"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "success": true, "message": "ok" })),
        )
        .mount(&bridge)
        .await;
    let send = if send_status == 200 {
        ResponseTemplate::new(200).set_body_json(json!({ "success": true, "message": "ok" }))
    } else {
        ResponseTemplate::new(send_status).set_body_string("bridge down")
    };
    Mock::given(method("POST"))
        .and(path("/api/send"))
        .respond_with(send)
        .mount(&bridge)
        .await;
    bridge
}

/// Resolver stand-in answering `/play` with the live-radio contract.
async fn spawn_resolver() -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .mount(&resolver)
        .await;
    resolver
}

/// Satellite stand-in accepting every `/play-canned/<id>` and `/cancel-ack`.
async fn spawn_satellite() -> MockServer {
    let satellite = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path_regex(r"^/play-canned/.+$"))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({ "dispatched": true })))
        .mount(&satellite)
        .await;
    satellite
}

/// Live-wired config: not dry-run, TTS on, so the router's side-effects
/// reach the stand-ins and can be counted.
fn config(control_jid: &str, bridge: &MockServer, resolver: &MockServer, satellite: &MockServer) -> Config {
    Config {
        whatsapp_bridge_url: bridge.uri(),
        control_group_jid: control_jid.to_string(),
        resolver_url: resolver.uri(),
        satellite_url: satellite.uri(),
        dry_run: false,
        tts_enabled: true,
        timers_enabled: true,
        wake_phrase_strip_regex: String::new(),
        ..Config::test_default()
    }
}

async fn post_inbound(state: Arc<ServerState>, chat_jid: &str, message_id: &str, text: &str) -> (StatusCode, Value) {
    let body = json!({
        "chat_jid": chat_jid,
        "sender_jid": "alice@s.whatsapp.net",
        "message_id": message_id,
        "text": text,
        "timestamp": "2026-05-17T14:23:11Z",
    });
    let req = Request::builder()
        .method("POST")
        .uri("/whatsapp/inbound")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = router(state).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn hits(server: &MockServer, route: &str) -> usize {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == route)
        .count()
}

async fn wait_for_hits(server: &MockServer, route: &str, expected: usize) {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let n = hits(server, route).await;
        if n >= expected {
            return;
        }
        assert!(Instant::now() < deadline, "{route}: {n} hits, expected {expected} within {POLL_BUDGET:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Assert `route` stays at `max` hits for the quiesce window.
async fn assert_hits_stay_at(server: &MockServer, route: &str, max: usize) {
    let deadline = Instant::now() + QUIESCE_BUDGET;
    while Instant::now() < deadline {
        let n = hits(server, route).await;
        assert!(n <= max, "{route}: {n} hits, expected at most {max}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(hits(server, route).await, max, "{route}");
}

async fn wait_for_log(level: &str, kind: &str, reason: Option<&str>, message_id: &str) -> Vec<String> {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let lines = log_lines(level, kind, reason, message_id);
        if !lines.is_empty() {
            return lines;
        }
        assert!(Instant::now() < deadline, "no {level} {kind} line for {message_id}; logs:\n{}", all_logs());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The second POST of the same message_id is acked 200 with `dedup_hit`,
/// never reaches the skill router (the resolver's `/play` and the satellite's
/// canned ack stay at one call each), sends no second ▶️, and is debug-logged.
// spec: whatsapp-control/duplicate-webhook-for-the-same-message-id-does-not-dispatch-twice
#[tokio::test]
async fn duplicate_message_id_is_acked_debug_logged_and_not_redispatched() {
    logs();
    let (bridge, resolver, satellite) = (spawn_bridge(200).await, spawn_resolver().await, spawn_satellite().await);
    let state = ServerState::new(config(CONTROL_JID, &bridge, &resolver, &satellite)).expect("ServerState");
    let id = "DEDUP-M1";

    let (status1, body1) = post_inbound(state.clone(), CONTROL_JID, id, "play radio 4").await;
    assert_eq!(status1, StatusCode::OK);
    assert_eq!(body1["accepted"], json!(true), "got {body1}");
    // First dispatch ran the router: one resolver /play, one ▶️.
    wait_for_hits(&bridge, "/api/react", 1).await;
    assert_eq!(hits(&resolver, "/play").await, 1);

    let (status2, body2) = post_inbound(state.clone(), CONTROL_JID, id, "play radio 4").await;
    assert_eq!(status2, StatusCode::OK);
    assert_eq!(body2["dispatched"], json!(false), "got {body2}");
    assert_eq!(body2["reason"].as_str(), Some("dedup_hit"), "got {body2}");

    assert_hits_stay_at(&bridge, "/api/react", 1).await;
    assert_hits_stay_at(&resolver, "/play", 1).await;
    assert_hits_stay_at(&satellite, "/play-canned/playing_radio_4", 1).await;
    let lines = wait_for_log("DEBUG", "whatsapp_inbound_dropped", Some("dedup_hit"), id).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
}

/// With no control group configured, any inbound is acked 200 without
/// routing (no resolver call, no canned ack, no reaction, no reply) and is
/// debug-logged `control_jid_unset`.
// spec: whatsapp-control/empty-radiobox-control-group-jid-disables-inbound-dispatch
#[tokio::test]
async fn empty_control_group_jid_acks_without_routing_and_debug_logs() {
    logs();
    let (bridge, resolver, satellite) = (spawn_bridge(200).await, spawn_resolver().await, spawn_satellite().await);
    let state = ServerState::new(config("", &bridge, &resolver, &satellite)).expect("ServerState");
    let id = "UNSET-M1";

    let (status, body) = post_inbound(state.clone(), "anything@g.us", id, "play radio 4").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["dispatched"], json!(false), "got {body}");
    assert_eq!(body["reason"].as_str(), Some("control_jid_unset"), "got {body}");

    assert_hits_stay_at(&resolver, "/play", 0).await;
    assert_eq!(satellite.received_requests().await.unwrap_or_default().len(), 0);
    assert_eq!(bridge.received_requests().await.unwrap_or_default().len(), 0);
    let lines = wait_for_log("DEBUG", "whatsapp_inbound_dropped", Some("control_jid_unset"), id).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
}

/// The prose reply's `/api/send` answers 5xx after the timer was set: the
/// failure is warn-logged `whatsapp_send_failed`, the kitchen had already
/// spoken the confirmation (canned ack reached the satellite), and the
/// dispatch is still recorded as successful (`orch.recv` ok, ▶️ reaction).
// spec: whatsapp-control/prose-reply-send-failure-does-not-affect-dispatch-outcome
#[tokio::test]
async fn prose_reply_5xx_is_warned_and_dispatch_stays_successful() {
    logs();
    let (bridge, resolver, satellite) = (spawn_bridge(500).await, spawn_resolver().await, spawn_satellite().await);
    let state = ServerState::new(config(CONTROL_JID, &bridge, &resolver, &satellite)).expect("ServerState");
    let id = "SENDFAIL-M1";

    radiobox_common::span::test_capture_start();
    let (status, body) = post_inbound(state.clone(), CONTROL_JID, id, "set a 10 minute timer").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], json!(true), "got {body}");
    radiobox_common::span::test_capture_until_stage("orch.recv", POLL_BUDGET).await;
    let spans: Vec<Value> = radiobox_common::span::test_capture_take()
        .iter()
        .map(|l| serde_json::from_str(l).expect("span json"))
        .collect();

    // The prose reply was attempted once and the bridge answered 5xx.
    assert_eq!(hits(&bridge, "/api/send").await, 1);
    // Kitchen spoke first: the canned timer ack reached the satellite.
    assert_eq!(hits(&satellite, "/play-canned/timer-set-10-minutes").await, 1);
    let lines = wait_for_log("WARN", "whatsapp_send_failed", None, id).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    // Dispatch still successful: orch.recv ok with no failure outcome, and ▶️.
    let recv = spans
        .iter()
        .find(|s| s["stage"].as_str() == Some("orch.recv"))
        .expect("orch.recv");
    assert_eq!(recv["ok"], json!(true), "got {recv}");
    assert!(recv["attrs"].get("outcome").is_none(), "got {recv}");
    wait_for_hits(&bridge, "/api/react", 1).await;
    let reacts = bridge.received_requests().await.unwrap_or_default();
    let react: Value = reacts
        .iter()
        .find(|r| r.url.path() == "/api/react")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .unwrap();
    assert_eq!(react["emoji"].as_str(), Some("\u{25b6}\u{fe0f}"), "got {react}");
    assert!(!state.timer_service.snapshot().is_empty());
}
