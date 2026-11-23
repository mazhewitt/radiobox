//! episode-navigation fail-open: when the episode listing cannot be obtained
//! (a failure, or a timeout on both the request and its one retry), the
//! request plays the newest episode exactly as before the capability — the
//! candidate verbatim, no `episode_pid` — and the failure is logged. Covered
//! with and without an episode selector, through the MCP `play_audio` tool.
//!
//! Own test binary because the tests install a log-capturing subscriber.

mod mcp_contract_common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

const PROGRAMME: &str = "b006qshd";

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// The single More or Less Tier 1 candidate, as the orchestrator echoes it to
/// `/play/chosen` (`phonetic` is skipped when false).
fn candidate() -> Value {
    let mut c = contract("resolve-candidates/basic")["candidates"][0]
        .clone()
        .with_field("source", json!("tier1"));
    c.as_object_mut().unwrap().remove("phonetic");
    c
}

/// A resolver whose episode listing answers with `listing`; everything else a
/// More or Less play needs is stubbed from the contracts.
async fn resolver_with_listing(listing: ResponseTemplate) -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("resolve-candidates/basic").with_field("candidates", json!([candidate()])),
        ))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/programmes/{PROGRAMME}/episodes")))
        .respond_with(listing)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                contract("play-chosen/tier1-by-pid").without_field("episode_pid"),
            ),
        )
        .mount(&resolver)
        .await;
    resolver
}

/// Posts `play_audio` with `args` and returns (status, body, captured logs).
async fn play_logged(resolver: &MockServer, args: Value) -> (StatusCode, Value, String) {
    // The candidates route (`/resolve/candidates`) is the ranked on-demand path.
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    // Current-thread runtime: the spawned orchestrator logs into this subscriber.
    let sub_guard = tracing::subscriber::set_default(subscriber);
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(&orchestrator.base_url, "/mcp/tools/play_audio", args).await;
    drop(sub_guard);
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    (status, body, logs)
}

/// The one play the resolver saw: the candidate verbatim, no `episode_pid`.
async fn assert_played_as_today(resolver: &MockServer) {
    let plays: Vec<Value> = resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.url.path() == "/play/chosen")
        .map(|r| serde_json::from_slice(&r.body).expect("json body"))
        .collect();
    assert_eq!(plays, vec![candidate()], "one plain play of the newest");
}

async fn listing_requests(resolver: &MockServer) -> usize {
    resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == format!("/programmes/{PROGRAMME}/episodes"))
        .count()
}

fn line<'a>(logs: &'a str, needle: &str) -> &'a str {
    logs.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no log line containing {needle:?} in: {logs}"))
}

// spec: episode-navigation/listing-unavailable-falls-open-to-today-s-behaviour
#[tokio::test]
async fn a_failed_listing_plays_the_newest_as_today_and_logs_the_failure() {
    let _guard = lock_env();
    let resolver = resolver_with_listing(
        ResponseTemplate::new(500).set_body_json(contract("errors/upstream_bad")),
    )
    .await;

    let (status, body, logs) = play_logged(&resolver, json!({ "name": "more or less", "heard_text": "play more or less" })).await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body.get("spoken_confirmation").is_none(), "{body}");
    assert_played_as_today(&resolver).await;
    let l = line(&logs, "episode listing unavailable; playing the newest episode as before");
    assert!(l.contains("WARN"), "{l}");
    assert!(l.contains("episode.decision=\"listing_unavailable\""), "{l}");
}

// spec: episode-navigation/listing-unavailable-falls-open-to-today-s-behaviour
#[tokio::test]
async fn a_listing_that_times_out_twice_plays_the_newest_as_today_and_logs_the_failure() {
    let _guard = lock_env();
    // Longer than the 4 s listing budget, on the first request and the retry.
    let resolver = resolver_with_listing(
        ResponseTemplate::new(200)
            .set_body_json(contract("programmes-episodes/plain"))
            .set_delay(Duration::from_secs(6)),
    )
    .await;

    let (status, body, logs) = play_logged(&resolver, json!({ "name": "more or less", "heard_text": "play more or less" })).await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body.get("spoken_confirmation").is_none(), "{body}");
    assert_eq!(listing_requests(&resolver).await, 2, "the request and one retry");
    assert_played_as_today(&resolver).await;
    let l = line(&logs, "episode listing unavailable; playing the newest episode as before");
    assert!(l.contains("WARN"), "{l}");
}

// spec: episode-navigation/listing-unavailable-with-a-selector-falls-open-to-the-newest
#[tokio::test]
async fn a_failed_listing_with_a_selector_plays_the_newest_as_today_and_logs_the_failure() {
    let _guard = lock_env();
    let resolver = resolver_with_listing(
        ResponseTemplate::new(500).set_body_json(contract("errors/upstream_bad")),
    )
    .await;

    let (status, body, logs) = play_logged(
        &resolver,
        json!({ "name": "more or less", "heard_text": "play the previous more or less", "episode": "previous" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body.get("spoken_confirmation").is_none(), "{body}");
    assert_played_as_today(&resolver).await;
    let l = line(
        &logs,
        "episode listing unavailable for a selector; playing the newest episode as before",
    );
    assert!(l.contains("WARN"), "{l}");
    assert!(l.contains("episode.decision=\"listing_unavailable\""), "{l}");
}
