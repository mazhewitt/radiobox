//! Tests for `whatsapp_inbound.rs`, split out of the source file so the
//! 800-line tripwire measures production code. Declared from the parent with
//! `#[path]`, so it stays a child module and `use super::*` reaches the
//! private items under test unchanged.

use super::*;
use crate::config::Config;
use crate::server::ServerState;
use axum::extract::State;
use axum::Json;
use axum::{routing::post, Router};
use serde_json::Value;
use std::sync::{Arc, Mutex as StdMutex};

fn test_config(
    bridge_url: String,
    control_group_jid: &str,
    whatsapp_inbound_lru_size: usize,
) -> Config {
    Config {
        whatsapp_bridge_url: bridge_url,
        control_group_jid: control_group_jid.to_string(),
        whatsapp_inbound_lru_size,
        wake_phrase_strip_regex: String::new(),
        spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-test-spotify-token.json"),
        ..Config::test_default()
    }
}

#[derive(Default, Clone)]
struct BridgeCalls {
    react: Arc<StdMutex<Vec<Value>>>,
    send: Arc<StdMutex<Vec<Value>>>,
}

async fn spawn_bridge_stub() -> (String, tokio::task::JoinHandle<()>, BridgeCalls) {
    let calls = BridgeCalls::default();
    let react_calls = calls.react.clone();
    let send_calls = calls.send.clone();
    let app = Router::new()
        .route(
            "/api/react",
            post(move |Json(body): Json<Value>| {
                let calls = react_calls.clone();
                async move {
                    calls.lock().unwrap().push(body);
                    Json(serde_json::json!({ "success": true, "message": "ok" }))
                }
            }),
        )
        .route(
            "/api/send",
            post(move |Json(body): Json<Value>| {
                let calls = send_calls.clone();
                async move {
                    calls.lock().unwrap().push(body);
                    Json(serde_json::json!({ "success": true, "message": "ok" }))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), task, calls)
}

/// Build a `ServerState` wired to the given stub bridge. `text`-based
/// dispatch will still reach the real skill router, but `dry_run=true`
/// short-circuits any resolver / Tier 2 work for regex-claimed skills.
async fn make_test_state(
    bridge_url: String,
    control_group_jid: &str,
    lru: usize,
) -> Arc<ServerState> {
    ServerState::new(test_config(bridge_url, control_group_jid, lru)).expect("ServerState")
}

fn payload(chat_jid: &str, message_id: &str, text: &str) -> InboundPayload {
    InboundPayload {
        chat_jid: chat_jid.to_string(),
        sender_jid: "alice@s.whatsapp.net".to_string(),
        message_id: message_id.to_string(),
        text: text.to_string(),
        timestamp: "2026-05-17T14:23:11Z".to_string(),
    }
}

async fn call_handler(
    state: Arc<ServerState>,
    payload: InboundPayload,
) -> axum::response::Response {
    post_whatsapp_inbound(State(state), Ok(Json(payload))).await
}

/// Poll a stub-bridge call counter (react or send) until it reaches
/// `expected` or the timeout expires. The handler now spawns the
/// dispatch + fan-out, so HTTP return is decoupled from side-effects.
async fn wait_for_count(
    target: &Arc<StdMutex<Vec<Value>>>,
    expected: usize,
    within: std::time::Duration,
) {
    let deadline = std::time::Instant::now() + within;
    loop {
        if target.lock().unwrap().len() >= expected {
            return;
        }
        if std::time::Instant::now() >= deadline {
            let observed = target.lock().unwrap().len();
            panic!("expected count to reach {expected} within {within:?}, observed {observed}");
        }
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Briefly poll asserting that a counter STAYS at or below `max`.
/// Used to verify a drop path does NOT subsequently dispatch.
async fn assert_count_stays_at(
    target: &Arc<StdMutex<Vec<Value>>>,
    max: usize,
    within: std::time::Duration,
) {
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        let n = target.lock().unwrap().len();
        assert!(n <= max, "count {n} exceeded max {max}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

// Dispatch happens in a tokio::spawn now — see `dispatch_and_fanout`.
// Most tests await stub-bridge counter polls instead of asserting
// synchronously on the call_handler return.
const POLL_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);
const QUIESCE_BUDGET: std::time::Duration = std::time::Duration::from_millis(150);

#[tokio::test]
async fn drops_when_chat_jid_does_not_match_allowlist() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    let resp = call_handler(state.clone(), payload("other@g.us", "M1", "stop")).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    // No background dispatch should have spawned; verify the stub
    // never receives a react or send within the quiesce window.
    assert_count_stays_at(&calls.react, 0, QUIESCE_BUDGET).await;
    assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
    // last_seen_at was updated regardless.
    assert!(state.inbound_last_seen_at.read().await.is_some());
}

#[tokio::test]
async fn drops_when_control_group_jid_is_empty() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "", 256).await;

    let resp = call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    assert_count_stays_at(&calls.react, 0, QUIESCE_BUDGET).await;
    assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
    // Spec D10: last-seen-at updates on every receipt (dispatched OR dropped).
    assert!(state.inbound_last_seen_at.read().await.is_some());
}

#[tokio::test]
async fn dedup_blocks_duplicate_message_id() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    // First send: dispatches, reacts once (eventually).
    let resp1 = call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
    assert_eq!(resp1.status(), axum::http::StatusCode::OK);
    wait_for_count(&calls.react, 1, POLL_BUDGET).await;

    // Second send with same message_id: dedup hit, no second react.
    let resp2 = call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
    assert_eq!(resp2.status(), axum::http::StatusCode::OK);
    assert_count_stays_at(&calls.react, 1, QUIESCE_BUDGET).await;
}

#[tokio::test]
async fn lru_size_respects_config() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    // cap = 2 → after inserting 3 distinct IDs, the first one is
    // evicted and a re-send dispatches again.
    let state = make_test_state(bridge_url, "allowed@g.us", 2).await;

    call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
    call_handler(state.clone(), payload("allowed@g.us", "M2", "stop")).await;
    call_handler(state.clone(), payload("allowed@g.us", "M3", "stop")).await;
    wait_for_count(&calls.react, 3, POLL_BUDGET).await;

    // M1 is the oldest; cap=2 means inserting M3 evicted it.
    // Re-sending M1 → dispatches again.
    call_handler(state.clone(), payload("allowed@g.us", "M1", "stop")).await;
    wait_for_count(&calls.react, 4, POLL_BUDGET).await;
}

#[tokio::test]
async fn allowlisted_dispatch_emits_play_reaction() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    let resp = call_handler(state, payload("allowed@g.us", "MX", "stop")).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);

    wait_for_count(&calls.react, 1, POLL_BUDGET).await;
    let reacts = calls.react.lock().unwrap().clone();
    let body = &reacts[0];
    assert_eq!(body["message_id"].as_str(), Some("MX"));
    assert_eq!(body["chat_jid"].as_str(), Some("allowed@g.us"));
    // Successful dispatch → ▶️ glyph.
    assert_eq!(body["emoji"].as_str(), Some("\u{25b6}\u{fe0f}"));
    // No prose payload emitted by the playback-control "stop" path,
    // so /api/send must not be called.
    assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
}

/// wake-warmup-boop-race/04: a WhatsApp turn is unprompted kitchen speech,
/// so it nudges the A10's line-in gate (stopped on line-in → one resume).
#[tokio::test]
async fn allowlisted_dispatch_nudges_a10_line_in_gate() {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let a10 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "getPlayerStatus"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(r#"{"status":"stop","mode":"60"}"#),
        )
        .mount(&a10)
        .await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "setPlayerCmd:resume"))
        .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
        .mount(&a10)
        .await;
    let (bridge_url, _task, _calls) = spawn_bridge_stub().await;
    let mut cfg = test_config(bridge_url, "allowed@g.us", 256);
    cfg.subsystems.eq.gate_nudge_enabled = true;
    cfg.subsystems.eq.host = a10.uri().trim_start_matches("http://").to_string();
    let state = ServerState::new(cfg).expect("ServerState");

    let resp = call_handler(state, payload("allowed@g.us", "MN", "stop")).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);

    let resumes = || async {
        a10.received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| r.url.query().unwrap_or("").contains("setPlayerCmd:resume"))
            .count()
    };
    let deadline = std::time::Instant::now() + POLL_BUDGET;
    while resumes().await == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "no resume reached the A10"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(resumes().await, 1);
}

#[tokio::test]
async fn dispatch_failure_emits_cross_reaction() {
    // ShoppingListSkill's regex claim fires on "add X to the shopping
    // list"; the dispatch path then validates RADIOBOX_SHOPPING_LIST_
    // GROUP_JID is non-empty. With it left empty in test_config(), the
    // dispatch returns SkillFailure → the inbound handler must emit
    // a ❌ reaction.
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    let resp = call_handler(
        state,
        payload("allowed@g.us", "MF", "add bread to the shopping list"),
    )
    .await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);

    wait_for_count(&calls.react, 1, POLL_BUDGET).await;
    let reacts = calls.react.lock().unwrap().clone();
    let body = &reacts[0];
    assert_eq!(body["message_id"].as_str(), Some("MF"));
    // ❌ glyph, not ▶️.
    assert_eq!(body["emoji"].as_str(), Some("\u{274c}"));
    // No prose-reply on failure path.
    assert_count_stays_at(&calls.send, 0, QUIESCE_BUDGET).await;
}

#[tokio::test]
async fn react_bridge_failure_does_not_change_dispatch_outcome() {
    // Bridge returns 5xx for /api/react. The handler must still ack
    // the webhook 200 OK (immediately, before dispatch) and the
    // background fan-out must attempt the react exactly once, log
    // at warn, and not retry. The bridge stays around for the
    // assertion via `_task`.
    let calls = BridgeCalls::default();
    let react_calls = calls.react.clone();
    let app = Router::new().route(
        "/api/react",
        post(move |Json(body): Json<Value>| {
            let calls = react_calls.clone();
            async move {
                calls.lock().unwrap().push(body);
                (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "bridge down")
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let _task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let state = make_test_state(format!("http://{addr}"), "allowed@g.us", 256).await;
    let resp = call_handler(state, payload("allowed@g.us", "M9", "stop")).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);

    let body_bytes = axum::body::to_bytes(resp.into_body(), 1_000_000)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    // New ack-then-dispatch envelope: `accepted: true`. The fan-out's
    // dispatch result is logged, not surfaced to the bridge.
    assert_eq!(body["accepted"], serde_json::json!(true));

    wait_for_count(&calls.react, 1, POLL_BUDGET).await;
    // No second attempt — the bridge-side react is not retried.
    assert_count_stays_at(&calls.react, 1, QUIESCE_BUDGET).await;
}

#[tokio::test]
async fn malformed_payload_returns_400_so_bridge_does_not_retry() {
    let (bridge_url, _task, _calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    // Simulate a malformed JSON by passing the rejection variant.
    // We can't easily build a `JsonRejection` value, so cover the path
    // by hitting the handler through the router with a bad body.
    let app = crate::http::router(state);
    use tower::ServiceExt;
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/whatsapp/inbound")
        .header("content-type", "application/json")
        .body(axum::body::Body::from("{not json"))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[test]
fn lru_returns_true_on_first_seen_then_false_on_dup() {
    let mut lru = DedupLru::new(8);
    assert!(lru.check_and_insert("M1"));
    assert!(!lru.check_and_insert("M1"));
    assert!(lru.check_and_insert("M2"));
    assert!(!lru.check_and_insert("M2"));
}

#[test]
fn lru_evicts_oldest_when_full() {
    let mut lru = DedupLru::new(2);
    assert!(lru.check_and_insert("M1"));
    assert!(lru.check_and_insert("M2"));
    // cap=2 full; inserting M3 evicts M1 (oldest).
    assert!(lru.check_and_insert("M3"));
    assert_eq!(lru.len(), 2);
    // M2 is still resident — dup.
    assert!(!lru.check_and_insert("M2"));
    // M1 was evicted: re-inserting returns true. That insert
    // evicts M2 (now the oldest), leaving [M3, M1].
    assert!(lru.check_and_insert("M1"));
    // M3 is still resident — dup.
    assert!(!lru.check_and_insert("M3"));
    // M2 was evicted in the previous step.
    assert!(lru.check_and_insert("M2"));
}

#[test]
fn lru_capacity_floors_at_one() {
    let mut lru = DedupLru::new(0);
    assert_eq!(lru.capacity(), 1);
    assert!(lru.check_and_insert("M1"));
    assert!(lru.check_and_insert("M2")); // evicts M1
    assert!(lru.check_and_insert("M1")); // re-inserts (M1 was evicted)
}

/// Satellite stub recording the canned ids POSTed to `/play-canned/<id>`.
async fn spawn_canned_satellite_stub() -> (
    String,
    tokio::task::JoinHandle<()>,
    Arc<StdMutex<Vec<String>>>,
) {
    let ids: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
    let tracked = ids.clone();
    let app = Router::new().route(
        "/play-canned/:id",
        post(
            move |axum::extract::Path(id): axum::extract::Path<String>| {
                let tracked = tracked.clone();
                async move {
                    tracked.lock().unwrap().push(id.clone());
                    (
                        axum::http::StatusCode::ACCEPTED,
                        Json(serde_json::json!({ "id": id, "dispatched": true })),
                    )
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), task, ids)
}

/// Regression for the issue-01 confirmation-seam migration: a
/// confirmation-bearing skill dispatched via WhatsApp must now BOTH speak
/// its ack in the kitchen (canned WAV via `/play-canned/<id>`) AND fan the
/// confirmation text out to the group chat. Before the migration the
/// WhatsApp path read a dead `tts_fallback_phrase` field and did neither
/// for canned timer acks.
#[tokio::test]
async fn confirmation_bearing_skill_dispatches_canned_wav_and_wa_reply() {
    let (bridge_url, _bridge_task, bridge_calls) = spawn_bridge_stub().await;
    let (sat_url, _sat_task, canned_ids) = spawn_canned_satellite_stub().await;

    // TTS on + not-dry-run so the satellite client actually POSTs;
    // timers on so `set a 10 minute timer` yields a canned confirmation.
    let mut cfg = test_config(bridge_url, "allowed@g.us", 256);
    cfg.dry_run = false;
    cfg.tts_enabled = true;
    cfg.timers_enabled = true;
    cfg.satellite_url = sat_url;
    let state = ServerState::new(cfg).expect("ServerState");

    let resp = call_handler(
        state.clone(),
        payload("allowed@g.us", "M1", "set a 10 minute timer"),
    )
    .await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);

    // Kitchen mirror: the bare canned id was dispatched to the satellite.
    let deadline = std::time::Instant::now() + POLL_BUDGET;
    loop {
        if canned_ids.lock().unwrap().first().map(String::as_str) == Some("timer-set-10-minutes") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "satellite never received /play-canned/timer-set-10-minutes; got {:?}",
            canned_ids.lock().unwrap()
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    // WhatsApp fan-out: the confirmation text landed in the group chat.
    wait_for_count(&bridge_calls.send, 1, POLL_BUDGET).await;
    let sent = bridge_calls.send.lock().unwrap();
    let body = sent.first().expect("one /api/send");
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some("Timer set for 10 minutes"),
        "WhatsApp reply must carry the confirmation text; got {body:?}"
    );
    assert!(!state.timer_service.snapshot().is_empty());
}

/// Take the captured spans once the dispatch's closing `orch.recv` lands. The
/// react is NOT a completion signal: `orch.recv` ends after the react response
/// returns, so taking at react-time races it.
async fn take_spans_until_recv(within: std::time::Duration) -> Vec<Value> {
    radiobox_common::span::test_capture_until_stage("orch.recv", within).await;
    radiobox_common::span::test_capture_take()
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).expect("span json"))
        .collect()
}

/// Unit A2 (.scratch/turn-audit-orchestrator-join-gap/01): the bridge sends
/// no `X-Radiobox-Turn`, so the background dispatch must open ONE
/// self-minted turn scope; every span it emits shares that turn_id.
#[tokio::test]
async fn background_dispatch_spans_share_one_turn_id() {
    let (bridge_url, _bridge_task, bridge_calls) = spawn_bridge_stub().await;
    let (sat_url, _sat_task, _canned_ids) = spawn_canned_satellite_stub().await;
    let mut cfg = test_config(bridge_url, "allowed@g.us", 256);
    cfg.dry_run = false;
    cfg.tts_enabled = true;
    cfg.timers_enabled = true;
    cfg.satellite_url = sat_url;
    let state = ServerState::new(cfg).expect("ServerState");

    radiobox_common::span::test_capture_start();
    let resp = call_handler(
        state.clone(),
        payload("allowed@g.us", "M1", "set a 10 minute timer"),
    )
    .await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let spans = take_spans_until_recv(POLL_BUDGET).await;

    let stages: std::collections::HashSet<&str> =
        spans.iter().filter_map(|s| s["stage"].as_str()).collect();
    assert!(
        stages.len() >= 2,
        "need >=2 distinct span stages to prove sharing; got {spans:?}"
    );
    let ids: std::collections::HashSet<&str> =
        spans.iter().filter_map(|s| s["turn_id"].as_str()).collect();
    assert_eq!(
        ids.len(),
        1,
        "all dispatch spans must share one turn_id; got {spans:?}"
    );
    assert!(
        spans
            .iter()
            .all(|s| s["attrs"]["turn_id_origin"].as_str() == Some("self")),
        "every span of a self-minted turn must be tagged turn_id_origin=self; got {spans:?}"
    );
}

/// A failed WhatsApp dispatch (❌ path) must close its `orch.recv` span with
/// ok=false and `outcome=<failure kind>`, mirroring /say — otherwise any
/// orch.recv-based success query counts the failure as a success.
#[tokio::test]
async fn failed_dispatch_ends_recv_span_not_ok_with_outcome() {
    let (bridge_url, _task, _calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    radiobox_common::span::test_capture_start();
    let resp = call_handler(
        state,
        payload("allowed@g.us", "MF", "add bread to the shopping list"),
    )
    .await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let spans = take_spans_until_recv(POLL_BUDGET).await;
    let recv = spans
        .iter()
        .find(|s| s["stage"].as_str() == Some("orch.recv"))
        .expect("orch.recv");
    assert_eq!(recv["ok"], serde_json::json!(false), "got {recv:?}");
    assert!(
        recv["attrs"]["outcome"]
            .as_str()
            .is_some_and(|k| !k.is_empty()),
        "failed dispatch must record outcome kind; got {recv:?}"
    );
}

/// Success path: orch.recv ok=true and no `outcome` attr (spec: ok=true
/// with no outcome means success).
#[tokio::test]
async fn successful_dispatch_ends_recv_span_ok_without_outcome() {
    let (bridge_url, _task, _calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    radiobox_common::span::test_capture_start();
    call_handler(state, payload("allowed@g.us", "MS", "stop")).await;
    let spans = take_spans_until_recv(POLL_BUDGET).await;
    let recv = spans
        .iter()
        .find(|s| s["stage"].as_str() == Some("orch.recv"))
        .expect("orch.recv");
    assert_eq!(recv["ok"], serde_json::json!(true), "got {recv:?}");
    assert!(recv["attrs"].get("outcome").is_none(), "got {recv:?}");
}

/// .scratch/spec-trace-followups/17: `now_playing` speaks for itself and
/// returns `confirmation: None`, so the fan-out used to send nothing to
/// WhatsApp. The asker must get the spoken text back in the chat — once —
/// while the kitchen speaks it exactly once (no double-speak).
// spec: whatsapp-control/now-playing-replies-with-the-spoken-text-in-whatsapp
#[tokio::test]
async fn whats_playing_from_whatsapp_sends_spoken_text_once_and_speaks_once() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;

    radiobox_common::span::test_capture_start();
    let resp = call_handler(state, payload("allowed@g.us", "M1", "what's playing")).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let spans = take_spans_until_recv(POLL_BUDGET).await;

    let kitchen_speaks = spans
        .iter()
        .filter(|s| s["stage"].as_str() == Some("orch.tts.confirm"))
        .count();
    assert_eq!(kitchen_speaks, 1, "kitchen must speak exactly once; got {spans:?}");

    wait_for_count(&calls.send, 1, POLL_BUDGET).await;
    assert_count_stays_at(&calls.send, 1, QUIESCE_BUDGET).await;
    let sent = calls.send.lock().unwrap().clone();
    let body = &sent[0];
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some("Now playing <dry-run>"),
        "WhatsApp reply must carry the spoken text; got {body:?}"
    );
    assert!(
        body.to_string().contains("allowed@g.us"),
        "reply must go to the originating chat; got {body:?}"
    );

    let reacts = calls.react.lock().unwrap().clone();
    assert_eq!(reacts.len(), 1, "got {reacts:?}");
    assert!(reacts[0].to_string().contains("\u{25b6}\u{fe0f}"), "got {reacts:?}");
}

async fn response_json(resp: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 1_000_000)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// Stages of the spans one dispatch emitted, turn ids stripped.
fn span_stages(spans: &[Value]) -> Vec<String> {
    let mut stages: Vec<String> = spans
        .iter()
        .filter_map(|s| s["stage"].as_str().map(str::to_string))
        .collect();
    stages.sort();
    stages
}

/// Live-wired state for the Radio 4 test: not dry-run, TTS on, the resolver's
/// `/play` answered from the live-radio contract, canned acks recorded by a
/// satellite stub.
async fn live_radio_state(
    bridge_url: String,
) -> (
    Arc<ServerState>,
    wiremock::MockServer,
    tokio::task::JoinHandle<()>,
    Arc<StdMutex<Vec<String>>>,
) {
    use wiremock::matchers::{method, path};
    let resolver = wiremock::MockServer::start().await;
    wiremock::Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_json(crate::resolve::contracts::contract("play/live-radio")),
        )
        .mount(&resolver)
        .await;
    let (sat_url, sat_task, canned_ids) = spawn_canned_satellite_stub().await;
    let mut cfg = test_config(bridge_url, "allowed@g.us", 256);
    cfg.dry_run = false;
    cfg.tts_enabled = true;
    cfg.resolver_url = resolver.uri();
    cfg.satellite_url = sat_url;
    let state = ServerState::new(cfg).expect("ServerState");
    (state, resolver, sat_task, canned_ids)
}

/// Bodies of the `/play` requests the resolver stand-in received.
async fn resolver_play_bodies(resolver: &wiremock::MockServer) -> Vec<Value> {
    resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/play")
        .map(|r| serde_json::from_slice(&r.body).expect("play body json"))
        .collect()
}

/// "play radio 4" from the allowlisted group runs through the skill router
/// exactly as `/say` does: the same tool runs (play_live_radio asks the
/// resolver for bbc_radio_fourfm and live Radio 4 lands in BBC playback
/// memory), the kitchen speaks the same confirmation (the canned
/// `playing_radio_4` ack reaches the satellite, `orch.tts.confirm` ends ok),
/// the same span stages fire, and the originating message gets ▶️.
// spec: whatsapp-control/allowlisted-group-message-dispatches-via-the-existing-skill-router
#[tokio::test]
async fn allowlisted_play_radio_4_routes_like_say_and_speaks_the_ack() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let (state, resolver, _sat_task, canned_ids) = live_radio_state(bridge_url).await;
    assert!(state.playback.last_bbc().await.is_none());

    radiobox_common::span::test_capture_start();
    let resp = call_handler(state.clone(), payload("allowed@g.us", "M1", "play radio 4")).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let wa_spans = take_spans_until_recv(POLL_BUDGET).await;

    // The resolved tool ran: play_live_radio for bbc_radio_fourfm.
    assert_eq!(
        resolver_play_bodies(&resolver).await,
        vec![serde_json::json!({ "kind": "live_radio", "name": "bbc_radio_fourfm" })]
    );
    let last = state.playback.last_bbc().await.expect("a BBC play was recorded");
    assert_eq!(last.station_or_title, "bbc_radio_fourfm");
    assert!(matches!(last.kind, crate::server::BbcContentKind::Live), "got {last:?}");
    // Kitchen side-effect: the canned Radio 4 ack was played by the satellite,
    // inside one successful orch.tts.confirm.
    assert_eq!(*canned_ids.lock().unwrap(), vec!["playing_radio_4".to_string()]);
    let confirms: Vec<&Value> = wa_spans
        .iter()
        .filter(|s| s["stage"].as_str() == Some("orch.tts.confirm"))
        .collect();
    assert_eq!(confirms.len(), 1, "got {wa_spans:?}");
    assert_eq!(confirms[0]["ok"], serde_json::json!(true), "got {confirms:?}");
    wait_for_count(&calls.react, 1, POLL_BUDGET).await;
    assert_eq!(
        calls.react.lock().unwrap()[0]["emoji"].as_str(),
        Some("\u{25b6}\u{fe0f}")
    );

    // The same utterance through /say on a fresh state: same resolver call,
    // same canned ack, same span stages.
    let (bridge_url2, _task2, _calls2) = spawn_bridge_stub().await;
    let (say_state, say_resolver, _say_sat_task, say_canned_ids) =
        live_radio_state(bridge_url2).await;
    let app = crate::http::router(say_state.clone());
    use tower::ServiceExt;
    radiobox_common::span::test_capture_start();
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/say")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(r#"{"text":"play radio 4"}"#))
        .unwrap();
    let say_resp = app.oneshot(req).await.unwrap();
    assert!(say_resp.status().is_success(), "/say status {}", say_resp.status());
    let say_spans = take_spans_until_recv(POLL_BUDGET).await;
    assert_eq!(
        resolver_play_bodies(&say_resolver).await,
        resolver_play_bodies(&resolver).await
    );
    let say_last = say_state.playback.last_bbc().await.expect("/say BBC play");
    assert_eq!(say_last.station_or_title, last.station_or_title);
    assert_eq!(*say_canned_ids.lock().unwrap(), *canned_ids.lock().unwrap());
    assert_eq!(span_stages(&say_spans), span_stages(&wa_spans));
}

/// The dedup LRU lives in the process: a "restarted" orchestrator (a fresh
/// ServerState) dispatches a message_id the previous one already saw.
// spec: whatsapp-control/lru-is-in-memory-only
#[tokio::test]
async fn restarted_orchestrator_dispatches_a_previously_seen_message_id() {
    let (bridge_url, _task, calls) = spawn_bridge_stub().await;
    let before = make_test_state(bridge_url.clone(), "allowed@g.us", 256).await;
    call_handler(before.clone(), payload("allowed@g.us", "M1", "stop")).await;
    wait_for_count(&calls.react, 1, POLL_BUDGET).await;
    // Same process: dup.
    let dup = call_handler(before, payload("allowed@g.us", "M1", "stop")).await;
    assert_eq!(response_json(dup).await["reason"].as_str(), Some("dedup_hit"));

    let after = make_test_state(bridge_url, "allowed@g.us", 256).await;
    let resp = call_handler(after, payload("allowed@g.us", "M1", "stop")).await;
    assert_eq!(response_json(resp).await["accepted"], serde_json::json!(true));
    wait_for_count(&calls.react, 2, POLL_BUDGET).await;
    assert_eq!(calls.react.lock().unwrap()[1]["message_id"].as_str(), Some("M1"));
}

/// `/health` reports the receipt time of the last webhook, dispatched or dropped.
// spec: whatsapp-control/health-updates-inbound-last-seen-at-after-a-webhook
#[tokio::test]
async fn health_reports_inbound_last_seen_at_of_the_last_webhook() {
    use tower::ServiceExt;
    let (bridge_url, _task, _calls) = spawn_bridge_stub().await;
    let state = make_test_state(bridge_url, "allowed@g.us", 256).await;
    let health = || async {
        let req = axum::http::Request::builder()
            .uri("/health")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = crate::http::router(state.clone()).oneshot(req).await.unwrap();
        response_json(resp).await
    };
    assert_eq!(health().await["whatsapp"]["inbound_last_seen_at"], Value::Null);

    for (chat, id) in [("other@g.us", "D1"), ("allowed@g.us", "M1")] {
        let t0 = chrono::Utc::now();
        call_handler(state.clone(), payload(chat, id, "stop")).await;
        let t1 = chrono::Utc::now();
        let recorded = state.inbound_last_seen_at.read().await.clone().expect("stamped");
        let body = health().await;
        let seen = body["whatsapp"]["inbound_last_seen_at"]
            .as_str()
            .unwrap_or_else(|| panic!("no inbound_last_seen_at in {body}"));
        assert_eq!(seen, recorded);
        let at = chrono::DateTime::parse_from_rfc3339(seen).expect("rfc3339");
        assert!(at >= t0 - chrono::Duration::seconds(1) && at <= t1 + chrono::Duration::seconds(1), "{seen} not in [{t0}, {t1}]");
    }
}
