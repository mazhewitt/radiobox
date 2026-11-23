//! Episode navigation, "A failed seek is not claimed as a resume": the newest
//! episode has a resume point, the seek after playback starts fails; the
//! episode keeps playing from the start, the confirmation claims no position,
//! and the failure is logged.
//!
//! This file holds ONE test on purpose. tracing caches, process-wide, whether
//! each log callsite is enabled, and a thread-scoped capturing subscriber
//! loses the line when another test thread reaches the same callsite first.
//! The lib tests beside `a_failed_seek_never_says_from_n_minutes_in` reach
//! the same `episode resume seek failed` warn in parallel, so the log clause
//! is asserted here, in a binary with a single test and a process-global
//! subscriber (the `a10_gate_nudge_turn_id.rs` pattern).

mod mcp_contract_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

const PROGRAMME: &str = "b006qshd";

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

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

/// One candidate only, so the turn never reaches the LLM ranker.
async fn mock_candidates(resolver: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("resolve-candidates/basic").with_field(
                "candidates",
                json!([contract("resolve-candidates/basic")["candidates"][0]]),
            ),
        ))
        .mount(resolver)
        .await;
}

/// The newest episode is part-heard: it carries a resume point.
async fn mock_listing_with_resume_point(resolver: &MockServer) {
    let newest = contract("programmes-episodes/plain")["episodes"][0]
        .clone()
        .with_field("episode_pid", json!("m002"))
        .with_field("title", json!("Bare minimum"))
        .with_field("heard", json!(false))
        .with_field("resume_from_s", json!(840.0))
        .with_field("last_played_at", json!("2026-09-11T10:00:00Z"));
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("programmes-episodes/plain").with_field("episodes", json!([newest])),
        ))
        .mount(resolver)
        .await;
}

// spec: episode-navigation/a-failed-seek-is-not-claimed-as-a-resume
#[tokio::test]
async fn a_failed_resume_seek_keeps_playing_unclaimed_and_is_logged() {
    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("the only subscriber in this binary");

    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver).await;
    mock_listing_with_resume_point(&resolver).await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(body_partial_json(json!({ "episode_pid": "m002" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier1-by-pid").with_field("episode_pid", json!("m002")),
        ))
        .expect(1)
        .mount(&resolver)
        .await;
    // The resume seek fails.
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(500).set_body_json(contract("seek/internal-error")))
        .expect(1)
        .mount(&resolver)
        .await;
    // Nothing may stop the episode once the seek has failed: it keeps playing.
    Mock::given(method("POST"))
        .and(path("/stop"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&resolver)
        .await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({ "name": "more or less", "heard_text": "play more or less" }),
    )
    .await;

    // A failed seek is never a failed turn: the episode plays, from the start.
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "body: {body}");
    assert_eq!(body["result"]["episode_pid"], "m002", "body: {body}");
    assert_eq!(body["result"]["state"], "playing", "body: {body}");
    assert!(
        body["result"]["resume_from_s"].is_null(),
        "no position may be claimed: {body}"
    );
    // Today's plain "Playing more or less": no title, no "from N minutes in".
    assert!(
        body["result"].get("spoken_confirmation").is_none(),
        "the plain confirmation carries no suffix: {body}"
    );

    let logged = logs.text();
    assert!(
        logged.lines().any(|line| line.contains("WARN")
            && line.contains("episode.seek_failed=true")
            && line.contains("episode resume seek failed")),
        "the failed seek must be logged; got: {logged}"
    );
    drop(resolver);
}
