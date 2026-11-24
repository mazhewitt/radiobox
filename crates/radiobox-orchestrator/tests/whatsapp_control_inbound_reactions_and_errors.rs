//! whatsapp-control: the ▶️ / ❌ reactions an inbound command earns, the
//! reaction-failure warn log, the non-allowlisted drop, and the kitchen-side
//! speech that mirrors voice, driven through `POST /whatsapp/inbound` with
//! wiremock stand-ins for the bridge, the resolver, the satellite, Piper and
//! Ollama.
//!
//! Own binary with a process-global subscriber, for the reason given in
//! `whatsapp_control_inbound_drop_and_send_failure_logs.rs`: tracing caches
//! callsite interest process-wide, so a thread-scoped subscriber can miss a
//! line another thread reached first. Tests separate their lines by a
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
const PLAY: &str = "\u{25b6}\u{fe0f}";
const CROSS: &str = "\u{274c}";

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

fn all_logs() -> String {
    String::from_utf8_lossy(&logs().0.lock().unwrap()).to_string()
}

/// Captured lines at `level` with `kind` and `message_id` (and `reason`, if given).
fn log_lines(level: &str, kind: &str, reason: Option<&str>, message_id: &str) -> Vec<String> {
    let has = |line: &str, key: &str, value: &str| {
        line.contains(&format!("{key}=\"{value}\"")) || line.contains(&format!("{key}={value} "))
            || line.ends_with(&format!("{key}={value}"))
    };
    all_logs()
        .lines()
        .filter(|l| l.contains(level))
        .filter(|l| has(l, "kind", kind))
        .filter(|l| has(l, "message_id", message_id))
        .filter(|l| reason.map_or(true, |r| has(l, "reason", r)))
        .map(str::to_string)
        .collect()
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

/// Bridge stand-in: `/api/react` answers `react_status`, `/api/send` succeeds.
async fn spawn_bridge(react_status: u16) -> MockServer {
    let bridge = MockServer::start().await;
    let react = if react_status == 200 {
        ResponseTemplate::new(200).set_body_json(json!({ "success": true, "message": "ok" }))
    } else {
        ResponseTemplate::new(react_status).set_body_string("bridge down")
    };
    Mock::given(method("POST")).and(path("/api/react")).respond_with(react).mount(&bridge).await;
    Mock::given(method("POST"))
        .and(path("/api/send"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": true, "message": "ok" })))
        .mount(&bridge)
        .await;
    bridge
}

/// Resolver stand-in answering `/play` with the live-radio contract, or with
/// the `upstream_bad` error contract at `error_status`.
async fn spawn_resolver(error_status: Option<u16>) -> MockServer {
    let resolver = MockServer::start().await;
    let play = match error_status {
        None => ResponseTemplate::new(200).set_body_json(contract("play/live-radio")),
        Some(status) => ResponseTemplate::new(status).set_body_json(contract("errors/upstream_bad")),
    };
    Mock::given(method("POST")).and(path("/play")).respond_with(play).mount(&resolver).await;
    resolver
}

/// Satellite stand-in answering every `/play-canned/<id>`: 202 plays the
/// canned WAV, 404 (unknown id) sends the confirmation on to Piper.
async fn spawn_satellite(canned_status: u16) -> MockServer {
    let satellite = MockServer::start().await;
    let canned = if canned_status == 202 {
        ResponseTemplate::new(202).set_body_json(json!({ "dispatched": true }))
    } else {
        ResponseTemplate::new(canned_status).set_body_json(json!({ "error": "unknown canned id" }))
    };
    Mock::given(method("POST"))
        .and(path_regex(r"^/play-canned/.+$"))
        .respond_with(canned)
        .mount(&satellite)
        .await;
    satellite
}

/// Piper stand-in: every `/speak` succeeds.
async fn spawn_piper() -> MockServer {
    let piper = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 1234, "audio_out": "default",
            "voice": "en_GB-northern_english_male-medium", "chars": 18,
        })))
        .mount(&piper)
        .await;
    piper
}

struct Stands {
    bridge: MockServer,
    resolver: MockServer,
    satellite: MockServer,
    piper: MockServer,
}

impl Stands {
    async fn new(react_status: u16, resolver_error: Option<u16>) -> Self {
        Self::with_canned(react_status, resolver_error, 202).await
    }

    async fn with_canned(react_status: u16, resolver_error: Option<u16>, canned_status: u16) -> Self {
        Self {
            bridge: spawn_bridge(react_status).await,
            resolver: spawn_resolver(resolver_error).await,
            satellite: spawn_satellite(canned_status).await,
            piper: spawn_piper().await,
        }
    }

    /// Canned ids the satellite was asked to play, in order.
    async fn canned(&self) -> Vec<String> {
        self.satellite
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter_map(|r| r.url.path().strip_prefix("/play-canned/").map(str::to_string))
            .collect()
    }

    /// Live-wired state: not dry-run, TTS on, so the router's side-effects
    /// reach the stand-ins and can be counted.
    fn state(&self) -> Arc<ServerState> {
        let cfg = Config {
            whatsapp_bridge_url: self.bridge.uri(),
            control_group_jid: CONTROL_JID.to_string(),
            resolver_url: self.resolver.uri(),
            satellite_url: self.satellite.uri(),
            tts_url: self.piper.uri(),
            tts_timeout_secs: 5,
            dry_run: false,
            tts_enabled: true,
            wake_phrase_strip_regex: String::new(),
            ..Config::test_default()
        };
        ServerState::new(cfg).expect("ServerState")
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

/// The same utterance through `/say`, as the voice path would run it.
async fn post_say(state: Arc<ServerState>, text: &str) {
    let req = Request::builder()
        .method("POST")
        .uri("/say")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "text": text }).to_string()))
        .unwrap();
    let _ = router(state).oneshot(req).await.unwrap();
}

async fn bodies(server: &MockServer, route: &str) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == route)
        .map(|r| serde_json::from_slice(&r.body).unwrap_or(Value::Null))
        .collect()
}

async fn hits(server: &MockServer, route: &str) -> usize {
    bodies(server, route).await.len()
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

/// Spans of the dispatch, taken once its closing `orch.recv` landed.
async fn spans_until_recv() -> Vec<Value> {
    radiobox_common::span::test_capture_until_stage("orch.recv", POLL_BUDGET).await;
    radiobox_common::span::test_capture_take()
        .iter()
        .map(|l| serde_json::from_str(l).expect("span json"))
        .collect()
}

fn stage<'a>(spans: &'a [Value], name: &str) -> Vec<&'a Value> {
    spans.iter().filter(|s| s["stage"].as_str() == Some(name)).collect()
}

/// Texts Piper was asked to speak.
async fn spoken(piper: &MockServer) -> Vec<String> {
    bodies(piper, "/speak")
        .await
        .iter()
        .filter_map(|b| b["text"].as_str().map(str::to_string))
        .collect()
}

/// A message from a chat other than the control group is acked 200 without
/// reaching the skill router (no resolver call, no canned ack, no Piper), no
/// reaction or reply is attempted, and it is debug-logged `chat_jid_mismatch`.
// spec: whatsapp-control/non-allowlisted-chat-is-dropped
#[tokio::test]
async fn non_allowlisted_chat_is_acked_not_routed_not_reacted_and_debug_logged() {
    logs();
    let stands = Stands::new(200, None).await;
    let state = stands.state();
    let id = "MISMATCH-M1";

    let (status, body) = post_inbound(state, "stranger@g.us", id, "play radio 4").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["dispatched"], json!(false), "got {body}");
    assert_eq!(body["reason"].as_str(), Some("chat_jid_mismatch"), "got {body}");

    assert_hits_stay_at(&stands.resolver, "/play", 0).await;
    assert_eq!(stands.satellite.received_requests().await.unwrap_or_default().len(), 0);
    assert_eq!(stands.piper.received_requests().await.unwrap_or_default().len(), 0);
    assert_eq!(stands.bridge.received_requests().await.unwrap_or_default().len(), 0);
    let lines = wait_for_log("DEBUG", "whatsapp_inbound_dropped", Some("chat_jid_mismatch"), id).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
}

/// "play radio 4" dispatches play_live_radio: the originating message gets
/// one ▶️ addressed by the payload's message_id and chat_jid, the kitchen
/// plays its normal canned Radio 4 ack inside one successful
/// `orch.tts.confirm`, and no prose `/api/send` echoes the confirmation.
// spec: whatsapp-control/successful-playback-command-emits-a-reaction
// spec: whatsapp-control/playback-verb-does-not-generate-a-wa-prose-reply
#[tokio::test]
async fn play_radio_4_reacts_play_speaks_the_ack_and_sends_no_prose_reply() {
    logs();
    let stands = Stands::new(200, None).await;
    let state = stands.state();

    radiobox_common::span::test_capture_start();
    let (status, _) = post_inbound(state, CONTROL_JID, "PLAY-M1", "play radio 4").await;
    assert_eq!(status, StatusCode::OK);
    let spans = spans_until_recv().await;

    assert_eq!(
        bodies(&stands.resolver, "/play").await,
        vec![json!({ "kind": "live_radio", "name": "bbc_radio_fourfm" })]
    );
    wait_for_hits(&stands.bridge, "/api/react", 1).await;
    let reacts = bodies(&stands.bridge, "/api/react").await;
    assert_eq!(reacts.len(), 1, "{reacts:?}");
    assert_eq!(reacts[0]["emoji"].as_str(), Some(PLAY), "{reacts:?}");
    assert_eq!(reacts[0]["message_id"].as_str(), Some("PLAY-M1"), "{reacts:?}");
    assert_eq!(reacts[0]["chat_jid"].as_str(), Some(CONTROL_JID), "{reacts:?}");

    assert_eq!(stands.canned().await, vec!["playing_radio_4".to_string()]);
    let confirms = stage(&spans, "orch.tts.confirm");
    assert_eq!(confirms.len(), 1, "{spans:?}");
    assert_eq!(confirms[0]["ok"], json!(true), "{confirms:?}");

    // "Normal" = what the voice path does for the same words: the canned ack
    // played, Piper left silent because the canned WAV was there.
    let voice = Stands::new(200, None).await;
    post_say(voice.state(), "play radio 4").await;
    assert_eq!(stands.canned().await, voice.canned().await);
    assert_eq!(spoken(&stands.piper).await, spoken(&voice.piper).await);
    assert_eq!(spoken(&stands.piper).await, Vec::<String>::new());

    assert_hits_stay_at(&stands.bridge, "/api/send", 0).await;
}

/// "play radio 4" when the satellite has no canned Radio 4 WAV (404): the
/// kitchen's confirmation falls through to Piper, which speaks exactly what
/// the voice path (`/say`) speaks for the same words, and the message still
/// gets ▶️ for the successful dispatch.
// spec: whatsapp-control/successful-playback-command-emits-a-reaction
#[tokio::test]
async fn play_radio_4_canned_miss_speaks_the_voice_piper_confirmation_and_reacts_play() {
    logs();
    let stands = Stands::with_canned(200, None, 404).await;

    radiobox_common::span::test_capture_start();
    let (status, _) = post_inbound(stands.state(), CONTROL_JID, "PIPER-M1", "play radio 4").await;
    assert_eq!(status, StatusCode::OK);
    let spans = spans_until_recv().await;

    assert_eq!(hits(&stands.resolver, "/play").await, 1);
    wait_for_hits(&stands.bridge, "/api/react", 1).await;
    let reacts = bodies(&stands.bridge, "/api/react").await;
    assert_eq!(reacts.len(), 1, "{reacts:?}");
    assert_eq!(reacts[0]["emoji"].as_str(), Some(PLAY), "{reacts:?}");
    assert_eq!(reacts[0]["message_id"].as_str(), Some("PIPER-M1"), "{reacts:?}");
    assert_eq!(reacts[0]["chat_jid"].as_str(), Some(CONTROL_JID), "{reacts:?}");

    assert_eq!(stands.canned().await, vec!["playing_radio_4".to_string()]);
    let wa_spoken = spoken(&stands.piper).await;
    assert_eq!(wa_spoken.len(), 1, "Piper did not speak the confirmation; spans {spans:?}");
    let confirms = stage(&spans, "orch.tts.confirm");
    assert_eq!(confirms.len(), 1, "{spans:?}");
    assert_eq!(confirms[0]["ok"], json!(true), "{confirms:?}");

    let voice = Stands::with_canned(200, None, 404).await;
    post_say(voice.state(), "play radio 4").await;
    assert_eq!(stands.canned().await, voice.canned().await);
    assert_eq!(wa_spoken, spoken(&voice.piper).await);
}

/// `/api/react` answers 5xx: the failure is warn-logged
/// `whatsapp_react_failed`, the dispatch is still recorded as successful
/// (`orch.recv` ok, no failure outcome), and the kitchen's Radio 4 ack and
/// the playback itself had already happened.
// spec: whatsapp-control/reaction-failure-is-logged-but-does-not-change-the-dispatch-outcome
#[tokio::test]
async fn react_5xx_is_warned_and_dispatch_and_kitchen_audio_stand() {
    logs();
    let stands = Stands::new(500, None).await;
    let state = stands.state();
    let id = "REACTFAIL-M1";

    radiobox_common::span::test_capture_start();
    let (status, _) = post_inbound(state.clone(), CONTROL_JID, id, "play radio 4").await;
    assert_eq!(status, StatusCode::OK);
    let spans = spans_until_recv().await;

    assert_eq!(hits(&stands.bridge, "/api/react").await, 1);
    let lines = wait_for_log("WARN", "whatsapp_react_failed", None, id).await;
    assert_eq!(lines.len(), 1, "{lines:?}");

    let recv = stage(&spans, "orch.recv");
    assert_eq!(recv.len(), 1, "{spans:?}");
    assert_eq!(recv[0]["ok"], json!(true), "{recv:?}");
    assert!(recv[0]["attrs"].get("outcome").is_none(), "{recv:?}");

    assert_eq!(hits(&stands.satellite, "/play-canned/playing_radio_4").await, 1);
    assert_eq!(hits(&stands.resolver, "/play").await, 1);
    let last = state.playback.last_bbc().await.expect("Radio 4 recorded as playing");
    assert_eq!(last.station_or_title, "bbc_radio_fourfm");
}

/// "play radio 4" with the resolver answering an error: the message gets
/// ❌, the kitchen speaks the same error the voice path (`/say`) speaks, and
/// the webhook was acked 200.
// spec: whatsapp-control/tool-execution-fails
#[tokio::test]
async fn play_radio_4_resolver_error_reacts_cross_and_speaks_the_voice_error() {
    logs();
    let stands = Stands::new(200, Some(500)).await;
    let state = stands.state();

    radiobox_common::span::test_capture_start();
    let (status, body) = post_inbound(state, CONTROL_JID, "TOOLFAIL-M1", "play radio 4").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], json!(true), "got {body}");
    let spans = spans_until_recv().await;

    assert_eq!(hits(&stands.resolver, "/play").await, 1);
    wait_for_hits(&stands.bridge, "/api/react", 1).await;
    let reacts = bodies(&stands.bridge, "/api/react").await;
    assert_eq!(reacts.len(), 1, "{reacts:?}");
    assert_eq!(reacts[0]["emoji"].as_str(), Some(CROSS), "{reacts:?}");
    assert_eq!(reacts[0]["message_id"].as_str(), Some("TOOLFAIL-M1"), "{reacts:?}");
    assert_eq!(stage(&spans, "orch.recv")[0]["ok"], json!(false), "{spans:?}");

    let wa_spoken = spoken(&stands.piper).await;
    assert!(!wa_spoken.is_empty(), "the kitchen spoke no error; spans {spans:?}");

    let voice = Stands::new(200, Some(500)).await;
    post_say(voice.state(), "play radio 4").await;
    assert_eq!(wa_spoken, spoken(&voice.piper).await);
}

/// Text no skill claims, and the aggregator LLM answers with prose and no
/// tool call: the message gets ❌, the kitchen speaks the same refusal the
/// voice path (`/say`) speaks, and the webhook was acked 200.
// spec: whatsapp-control/picker-cannot-select-a-tool
#[tokio::test]
async fn unclaimed_text_with_no_tool_picked_reacts_cross_and_speaks_the_voice_refusal() {
    logs();
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "gemma4:e4b-nvfp4",
            "message": { "role": "assistant", "content": "I am not sure what you mean." },
            "done": true,
        })))
        .mount(&ollama)
        .await;
    // Only this test reaches the aggregator, which reads the URL per call.
    std::env::set_var("OLLAMA_BASE_URL", ollama.uri());
    let utterance = "purple monkey dishwasher";
    let stands = Stands::new(200, None).await;

    radiobox_common::span::test_capture_start();
    let (status, body) = post_inbound(stands.state(), CONTROL_JID, "NOTOOL-M1", utterance).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], json!(true), "got {body}");
    let spans = spans_until_recv().await;

    assert!(hits(&ollama, "/api/chat").await >= 1, "the aggregator was never asked");
    assert_eq!(hits(&stands.resolver, "/play").await, 0);
    wait_for_hits(&stands.bridge, "/api/react", 1).await;
    let reacts = bodies(&stands.bridge, "/api/react").await;
    assert_eq!(reacts.len(), 1, "{reacts:?}");
    assert_eq!(reacts[0]["emoji"].as_str(), Some(CROSS), "{reacts:?}");
    assert_eq!(reacts[0]["message_id"].as_str(), Some("NOTOOL-M1"), "{reacts:?}");
    assert_eq!(stage(&spans, "orch.recv")[0]["ok"], json!(false), "{spans:?}");

    let wa_spoken = spoken(&stands.piper).await;
    assert!(!wa_spoken.is_empty(), "the kitchen spoke no refusal; spans {spans:?}");

    let voice = Stands::new(200, None).await;
    post_say(voice.state(), utterance).await;
    assert_eq!(wa_spoken, spoken(&voice.piper).await);
}
