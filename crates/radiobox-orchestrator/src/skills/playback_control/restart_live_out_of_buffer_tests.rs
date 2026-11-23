//! Restart on BBC live when the programme started further back than the HLS
//! buffer: the resolver refuses the seek with `seek_out_of_buffer`, and both
//! the MCP envelope and the voice path report `rewind_out_of_buffer`.
//! Every resolver body comes from `contracts/resolver/`.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use radiobox_voice::skill::{IntentVia, SkillOutcome};
use serde_json::{json, Value};
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::resolve::contracts::contract;
use crate::resolve::{Programme, Schedule};
use crate::server::ServerState;
use crate::skills::OrchestratorContext;

use super::dispatch_playback;
use super::tests_common::restart_resolved;

const STATION: &str = "bbc_radio_fourfm";

fn bbc_state(resolver_url: String) -> Arc<ServerState> {
    ServerState::new(Config {
        dry_run: false,
        resolver_url,
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/radiobox-restart-out-of-buffer-test-no-token.json",
        ),
        ..Config::test_default()
    })
    .expect("state")
}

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

/// Radio 4 live, programme started 5 h ago, resolver answers `/seek` with
/// `seek_out_of_buffer`. Asserts each adapter POSTed the seek back 5 h from
/// live, the MCP envelope is ok with the rewind_out_of_buffer result, and the
/// voice path speaks exactly "can't rewind that far on live radio".
// spec: playback/restart-on-bbc-live-when-target-is-past-hls-buffer
#[tokio::test]
async fn restart_bbc_live_past_hls_buffer_reports_rewind_out_of_buffer() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("seek/rewind-out-of-buffer")),
        )
        .expect(2)
        .mount(&resolver)
        .await;

    let state = bbc_state(resolver.uri());
    let now = chrono::Utc::now();
    let sched = Schedule {
        programmes: vec![Programme {
            pid: "m000long".to_string(),
            title: "Long Strand".to_string(),
            start_time: now - chrono::Duration::hours(5),
            end_time: now + chrono::Duration::minutes(30),
        }],
    };
    state
        .schedule_cache
        .write()
        .await
        .insert(STATION.to_string(), now.date_naive(), sched);

    let envelope = mcp_restart(&state).await;
    let outcome = voice_restart(&state).await;

    let bodies: Vec<Value> = resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/seek")
        .map(|r| r.body_json::<Value>().expect("seek body is json"))
        .collect();
    assert_eq!(bodies.len(), 2, "one seek per adapter: {bodies:?}");
    for body in &bodies {
        assert_eq!(body["mode"], json!("relative_back_from_live"), "{body}");
        let position_s = body["position_s"].as_u64().expect("integer position_s");
        // 5 h = 18000 s; allow the wall-clock second to tick mid-test.
        assert!((18000..=18001).contains(&position_s), "{body}");
    }

    let expected = json!({
        "action": "restart",
        "status": "rewind_out_of_buffer",
        "provider": "bbc",
        "kind": "live",
    });
    assert_eq!(envelope["ok"], json!(true), "{envelope}");
    assert_eq!(envelope["tool"], json!("playback_control"), "{envelope}");
    assert_eq!(envelope["error"], Value::Null, "{envelope}");
    assert_eq!(envelope["result"], expected, "{envelope}");
    assert_eq!(outcome.result, expected);
    assert_eq!(
        outcome.confirmation.expect("a spoken confirmation").text,
        "can't rewind that far on live radio"
    );
}
