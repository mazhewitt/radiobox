//! On-demand ranking driven end to end against a contract-shaped resolver
//! stub and a stub Ollama ranker: a non-empty set below the plausibility
//! floor still goes whole to the LLM and a valid pick plays, and the fast
//! path (deterministic clear, catalog short-circuit) plays without opening a
//! clarification or calling the LLM, while a `phonetic` top candidate is
//! never eligible for it.
//!
//! Own test binary because the tests install a log-capturing subscriber.

mod mcp_contract_common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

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

/// The contract's candidates with their scores (and `phonetic` flags)
/// overridden; `scores.len()` picks how many candidates the resolver returns.
fn candidates_with(scores: &[(f64, bool)]) -> Value {
    let basic = contract("resolve-candidates/basic");
    let list: Vec<Value> = scores
        .iter()
        .enumerate()
        .map(|(i, &(score, phonetic))| {
            basic["candidates"][i]
                .clone()
                .with_field("score", json!(score))
                .with_field("phonetic", json!(phonetic))
        })
        .collect();
    basic.with_field("candidates", Value::Array(list))
}

/// Mounts the resolver: `/resolve/candidates` returns `candidates`, and
/// `/play/chosen` must be called exactly `plays` times.
async fn mount_resolver(resolver: &MockServer, candidates: Value, plays: u64) {
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(candidates))
        .mount(resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")))
        .expect(plays)
        .mount(resolver)
        .await;
}

/// Mounts the Ollama ranker answering `content`, expected `calls` times.
async fn mount_ollama(ollama: &MockServer, content: &str, calls: u64) {
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "role": "assistant", "content": content },
            "done": true
        })))
        .expect(calls)
        .mount(ollama)
        .await;
}

struct Turn {
    status: StatusCode,
    body: Value,
    logs: String,
    /// Bodies of every request the ranker received.
    ranker_requests: Vec<String>,
}

/// Runs one `play_audio` turn, capturing the logs and verifying both mocks'
/// call-count expectations.
async fn play(candidates: Value, plays: u64, ranker_reply: &str, ranker_calls: u64) -> Turn {
    let _guard = lock_env();
    let resolver = MockServer::start().await;
    let ollama = MockServer::start().await;
    mount_resolver(&resolver, candidates, plays).await;
    mount_ollama(&ollama, ranker_reply, ranker_calls).await;

    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    env.set("OLLAMA_BASE_URL", &ollama.uri());

    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    // `#[tokio::test]` is a current-thread runtime, so the orchestrator task
    // is polled on this thread and logs into this subscriber.
    let sub_guard = tracing::subscriber::set_default(subscriber);
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({ "name": "more or less", "heard_text": "play more or less" }),
    )
    .await;
    drop(sub_guard);

    resolver.verify().await;
    ollama.verify().await;
    let ranker_requests = ollama
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/api/chat")
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    Turn {
        status,
        body,
        logs,
        ranker_requests,
    }
}

fn rank_line<'a>(logs: &'a str, rank_path: &str) -> &'a str {
    logs.lines()
        .find(|l| l.contains("on-demand ranked") && l.contains(rank_path))
        .unwrap_or_else(|| panic!("no on-demand ranked line with {rank_path} in: {logs}"))
}

fn assert_played_without_clarification(turn: &Turn) {
    assert_eq!(turn.status, StatusCode::OK, "body: {}", turn.body);
    assert_eq!(turn.body["ok"], Value::Bool(true), "body: {}", turn.body);
    assert!(
        turn.body.pointer("/result/clarify").is_none(),
        "a clarification was opened: {}",
        turn.body
    );
}

// spec: content-resolution/non-empty-set-below-the-plausibility-floor-still-reaches-the-llm
#[tokio::test]
async fn below_floor_set_goes_whole_to_the_llm_logs_llm_ranked_below_min_plausible_and_plays_the_pick(
) {
    // Both under MIN_PLAUSIBLE (0.4): nothing is plausible, the set is not empty.
    let turn = play(
        candidates_with(&[(0.2, false), (0.1, false)]),
        1,
        r#"{"index": 1, "reason": "the episode belongs to the stats spin-off"}"#,
        1,
    )
    .await;

    // The full set reached the ranker, not a refusal before it.
    let prompt = &turn.ranker_requests[0];
    assert!(prompt.contains("0: More or Less"), "{prompt}");
    assert!(prompt.contains("1: More or Less: Behind the Stats"), "{prompt}");

    let line = rank_line(&turn.logs, "rank_path=\"llm_ranked\"");
    assert!(line.contains("candidate selected"), "{line}");
    assert!(line.contains("below_min_plausible=true"), "{line}");
    assert!(line.contains("chosen_index=1"), "{line}");

    // The valid in-range pick proceeded to playback (`/play/chosen` once).
    assert_played_without_clarification(&turn);
}

// spec: content-resolution/the-fast-path-never-opens-a-window
#[tokio::test]
async fn deterministic_clear_plays_on_the_fast_path_without_the_llm_or_a_clarification() {
    // A runaway winner: over HIGH_CONFIDENCE (0.9) with more than the 0.3 margin.
    let turn = play(candidates_with(&[(1.0, false), (0.1, false)]), 1, "{}", 0).await;

    assert_played_without_clarification(&turn);
    let line = rank_line(&turn.logs, "rank_path=\"deterministic_clear\"");
    assert!(!line.contains("confirm_trigger"), "{line}");
    // Zero added latency: the ranker was never called (verified by `.expect(0)`).
    assert!(turn.ranker_requests.is_empty());
}

// spec: content-resolution/the-fast-path-never-opens-a-window
#[tokio::test]
async fn catalog_short_circuit_single_candidate_plays_on_the_fast_path_without_the_llm_or_a_clarification(
) {
    // The resolver's catalog short-circuit answers with one exact match.
    let turn = play(candidates_with(&[(1.0, false)]), 1, "{}", 0).await;

    assert_played_without_clarification(&turn);
    rank_line(&turn.logs, "rank_path=\"deterministic_clear\"");
    assert!(turn.ranker_requests.is_empty());
}

// spec: content-resolution/the-fast-path-never-opens-a-window
#[tokio::test]
async fn phonetic_top_candidate_is_never_eligible_for_deterministic_clear_whatever_its_score() {
    // Scored like a runaway exact match, but matched by sound: the fast path
    // must not take it, so the LLM branch runs (and its pick is confirmed,
    // which the MCP surface cannot do, so nothing plays).
    let turn = play(
        candidates_with(&[(1.0, true), (0.0, false)]),
        0,
        r#"{"index": 0, "reason": "sounds like it"}"#,
        1,
    )
    .await;

    assert!(
        !turn.logs.contains("rank_path=\"deterministic_clear\""),
        "a phonetic candidate auto-played: {}",
        turn.logs
    );
    assert_eq!(turn.ranker_requests.len(), 1);
    assert_ne!(turn.status, StatusCode::OK, "body: {}", turn.body);
}
