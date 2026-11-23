//! Restart scenarios driven end to end through both adapters: the MCP
//! `POST /mcp/tools/playback_control` route (full envelope) and the voice
//! `dispatch_playback` path (spoken confirmation), against one wiremock
//! resolver. Every resolver body comes from `contracts/resolver/`.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use radiobox_voice::skill::{IntentVia, SkillOutcome};
use serde_json::{json, Value};
use tower::ServiceExt;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::resolve::contracts::{contract, ContractExt};
use crate::resolve::{Programme, Schedule};
use crate::server::ServerState;
use crate::skills::OrchestratorContext;

use super::dispatch_playback;
use super::tests_common::restart_resolved;

const STATION: &str = "bbc_radio_fourfm";

/// Longer than the resolver client's 30 s request timeout.
const PAST_CLIENT_TIMEOUT: Duration = Duration::from_secs(45);

fn bbc_state(resolver_url: String) -> Arc<ServerState> {
    ServerState::new(Config {
        dry_run: false,
        resolver_url,
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/radiobox-restart-scenario-test-no-token.json",
        ),
        ..Config::test_default()
    })
    .expect("state")
}

/// POST `{ "action": "restart" }` to the MCP route and return the envelope.
async fn mcp_restart(state: &Arc<ServerState>) -> Value {
    let request = Request::builder()
        .method("POST")
        .uri("/mcp/tools/playback_control")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "action": "restart", "heard_text": "restart" }).to_string()))
        .unwrap();
    let response = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .expect("router response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json envelope")
}

async fn voice_restart(state: &Arc<ServerState>) -> SkillOutcome {
    let ctx = OrchestratorContext::new(state.clone());
    dispatch_playback(&ctx, &restart_resolved(), IntentVia::Regex)
        .await
        .expect("voice restart returns an outcome")
}

fn spoken(outcome: &SkillOutcome) -> String {
    outcome
        .confirmation
        .as_ref()
        .expect("a spoken confirmation")
        .text
        .clone()
}

async fn mount_state(resolver: &MockServer, body: Value) {
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(resolver)
        .await;
}

/// Every request the resolver saw, as "METHOD /path".
async fn resolver_calls(resolver: &MockServer) -> Vec<String> {
    resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect()
}

async fn seek_bodies(resolver: &MockServer) -> Vec<Value> {
    resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/seek")
        .map(|r| r.body_json::<Value>().expect("seek body is json"))
        .collect()
}

async fn cache_programme(state: &Arc<ServerState>, title: &str, started_ago: chrono::Duration) {
    let now = chrono::Utc::now();
    let sched = Schedule {
        programmes: vec![Programme {
            pid: "m000test".to_string(),
            title: title.to_string(),
            start_time: now - started_ago,
            end_time: now + chrono::Duration::minutes(10),
        }],
    };
    state
        .schedule_cache
        .write()
        .await
        .insert(STATION.to_string(), now.date_naive(), sched);
}

/// Drives MCP then voice restart on BBC live with PM started 50 minutes ago
/// and the resolver answering every `/seek` with `seek_reply`. Asserts both
/// `/seek` bodies are `{ position_s: 3000, mode: relative_back_from_live }`,
/// the MCP envelope and the voice result are the live-ok shape for PM, and
/// the voice path says "going back to the start of PM". The reported
/// `rewound_s` is the resolver's echo, or the posted distance when absent.
async fn assert_live_restart_to_programme_start(seek_reply: Value) {
    let echoed = seek_reply["rewound_s"].as_u64();
    let resolver = MockServer::start().await;
    mount_state(&resolver, contract("state/playing-live")).await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(seek_reply))
        .expect(2)
        .mount(&resolver)
        .await;

    let state = bbc_state(resolver.uri());
    cache_programme(&state, "PM", chrono::Duration::minutes(50)).await;

    let envelope = mcp_restart(&state).await;
    let outcome = voice_restart(&state).await;

    let bodies = seek_bodies(&resolver).await;
    assert_eq!(bodies.len(), 2, "one seek per adapter: {bodies:?}");
    let mut positions = Vec::new();
    for body in &bodies {
        assert_eq!(body["mode"], json!("relative_back_from_live"), "{body}");
        let position_s = body["position_s"].as_u64().expect("integer position_s");
        // 50 min = 3000 s; allow the wall-clock second to tick mid-test.
        assert!((3000..=3001).contains(&position_s), "{body}");
        positions.push(position_s);
    }

    let live_ok = |rewound_s: u64| {
        json!({
            "action": "restart",
            "provider": "bbc",
            "kind": "live",
            "rewound_s": rewound_s,
            "programme_title": "PM",
        })
    };
    assert_eq!(envelope["ok"], json!(true), "{envelope}");
    assert_eq!(envelope["tool"], json!("playback_control"), "{envelope}");
    assert_eq!(envelope["error"], Value::Null, "{envelope}");
    assert_eq!(envelope["result"], live_ok(echoed.unwrap_or(positions[0])));
    assert_eq!(outcome.result, live_ok(echoed.unwrap_or(positions[1])));
    assert!(
        spoken(&outcome).contains("going back to the start of PM"),
        "spoken: {}",
        spoken(&outcome)
    );
}

/// MCP + voice restart on BBC live mid-programme, run against both resolver
/// reply shapes: `rewound_s` echoed, and `rewound_s` omitted (the envelope
/// still reports the distance back to the programme start).
// spec: playback/restart-while-playing-bbc-live-mid-programme-seeks-back-to-programme-start
#[tokio::test]
async fn restart_bbc_live_mid_programme_seeks_back_to_programme_start() {
    assert_live_restart_to_programme_start(
        contract("seek/rewind-from-live").with_field("rewound_s", json!(3000)),
    )
    .await;
    assert_live_restart_to_programme_start(
        contract("seek/rewind-from-live").without_field("rewound_s"),
    )
    .await;
}

async fn assert_schedule_unavailable(resolver: &MockServer, state: &Arc<ServerState>) {
    let (envelope, outcome) = tokio::join!(mcp_restart(state), voice_restart(state));
    assert_eq!(envelope["ok"], json!(true), "{envelope}");
    assert_eq!(envelope["tool"], json!("playback_control"), "{envelope}");
    assert_eq!(envelope["error"], Value::Null, "{envelope}");
    assert_eq!(
        envelope["result"],
        json!({
            "action": "restart",
            "status": "schedule_unavailable",
            "provider": "bbc",
            "kind": "live",
        })
    );
    assert_eq!(spoken(&outcome), "couldn't find the start of this programme");
    let calls = resolver_calls(resolver).await;
    assert!(
        !calls.iter().any(|c| c == "POST /seek"),
        "/seek must not be called: {calls:?}"
    );
}

/// Schedule endpoint returns 5xx: no `/seek`, schedule_unavailable envelope,
/// "couldn't find the start of this programme".
// spec: playback/restart-on-bbc-live-when-schedule-lookup-fails
#[tokio::test]
async fn restart_bbc_live_schedule_5xx_refuses_without_seeking() {
    let resolver = MockServer::start().await;
    mount_state(&resolver, contract("state/playing-live")).await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/schedules/"))
        .respond_with(ResponseTemplate::new(503).set_body_json(contract("errors/upstream_bad")))
        .mount(&resolver)
        .await;
    let state = bbc_state(resolver.uri());
    assert_schedule_unavailable(&resolver, &state).await;
}

/// Schedule endpoint times out: same refusal, no `/seek`.
// spec: playback/restart-on-bbc-live-when-schedule-lookup-fails
#[tokio::test]
async fn restart_bbc_live_schedule_timeout_refuses_without_seeking() {
    let resolver = MockServer::start().await;
    mount_state(&resolver, contract("state/playing-live")).await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/schedules/"))
        .respond_with(ResponseTemplate::new(200).set_delay(PAST_CLIENT_TIMEOUT))
        .mount(&resolver)
        .await;
    let state = bbc_state(resolver.uri());
    assert_schedule_unavailable(&resolver, &state).await;
}

fn assert_only_state_was_called(calls: Vec<String>) {
    assert!(
        calls.iter().all(|c| c == "GET /state"),
        "only /state may be called: {calls:?}"
    );
}

async fn refusal_through_both_adapters(state: &Arc<ServerState>, status: &str, phrase: &str) {
    let (envelope, outcome) = tokio::join!(mcp_restart(state), voice_restart(state));
    assert_eq!(envelope["ok"], json!(true), "{envelope}");
    assert_eq!(envelope["tool"], json!("playback_control"), "{envelope}");
    assert_eq!(envelope["error"], Value::Null, "{envelope}");
    assert_eq!(
        envelope["result"],
        json!({ "action": "restart", "status": status })
    );
    assert_eq!(spoken(&outcome), phrase);
}

/// Resolver refuses the connection: resolver_unavailable, no provider call.
// spec: playback/restart-when-resolver-is-unreachable-returns-resolver-unavailable-refusal
#[tokio::test]
async fn restart_resolver_unreachable_refuses() {
    // Port 1 refuses the connection; no other server exists to be called.
    let state = bbc_state("http://127.0.0.1:1".to_string());
    refusal_through_both_adapters(
        &state,
        "resolver_unavailable",
        "Sorry, I can't reach the player right now.",
    )
    .await;
}

/// Resolver `/state` times out: resolver_unavailable, no other call made.
// spec: playback/restart-when-resolver-is-unreachable-returns-resolver-unavailable-refusal
#[tokio::test]
async fn restart_resolver_state_timeout_refuses() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(contract("state/playing-live"))
                .set_delay(PAST_CLIENT_TIMEOUT),
        )
        .mount(&resolver)
        .await;
    let state = bbc_state(resolver.uri());
    refusal_through_both_adapters(
        &state,
        "resolver_unavailable",
        "Sorry, I can't reach the player right now.",
    )
    .await;
    assert_only_state_was_called(resolver_calls(&resolver).await);
}

/// `/state` idle or stopped: nothing_playing, only `/state` is called.
// spec: playback/restart-with-nothing-playing-returns-refusal
#[tokio::test]
async fn restart_with_nothing_playing_refuses_for_idle_and_stopped() {
    for case in ["state/idle", "state/stopped"] {
        let resolver = MockServer::start().await;
        mount_state(&resolver, contract(case)).await;
        let state = bbc_state(resolver.uri());
        refusal_through_both_adapters(&state, "nothing_playing", "nothing's playing to restart")
            .await;
        assert_only_state_was_called(resolver_calls(&resolver).await);
    }
}

/// BBC on-demand mid-episode: MCP restart POSTs `{ position_s: 0 }` to
/// `/seek` and answers ok with provider bbc.
// spec: playback/restart-while-current-provider-is-bbc-on-demand-seeks-resolver-to-0
#[tokio::test]
async fn restart_bbc_on_demand_seeks_resolver_to_zero() {
    let resolver = MockServer::start().await;
    let on_demand = contract("state/playing-on-demand");
    assert!(on_demand["mediaTime"].as_f64().unwrap_or(0.0) > 0.0);
    mount_state(&resolver, on_demand).await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("seek/absolute")))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state(resolver.uri());
    let envelope = mcp_restart(&state).await;
    assert_eq!(envelope["ok"], json!(true), "{envelope}");
    assert_eq!(envelope["error"], Value::Null, "{envelope}");
    assert_eq!(envelope["result"]["action"], json!("restart"), "{envelope}");
    assert_eq!(envelope["result"]["provider"], json!("bbc"), "{envelope}");

    assert_eq!(seek_bodies(&resolver).await, vec![json!({ "position_s": 0 })]);
}
