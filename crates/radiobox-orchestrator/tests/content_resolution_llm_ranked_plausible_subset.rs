//! An ambiguous on-demand query resolved by the LLM ranker, driven end to end:
//! a contract-shaped resolver stub returns a merged list with two plausible
//! candidates and one below `MIN_PLAUSIBLE`, a recording Ollama stub answers
//! with an index, and the test checks the prompt the ranker was sent (only the
//! plausible titles, numbered, no tier or `phonetic` annotation, the default
//! model), the candidate that was played, and the `llm_ranked` log line.
//!
//! Own test binary because the test installs a log-capturing subscriber.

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

/// Unsets an env var for the guard's lifetime, restoring it on drop.
struct UnsetVar {
    key: &'static str,
    prev: Option<String>,
}

impl UnsetVar {
    fn new(key: &'static str) -> Self {
        let prev = std::env::var(key).ok();
        std::env::remove_var(key);
        Self { key, prev }
    }
}

impl Drop for UnsetVar {
    fn drop(&mut self) {
        if let Some(v) = &self.prev {
            std::env::set_var(self.key, v);
        }
    }
}

async fn received_bodies(server: &MockServer, route: &str) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.url.path() == route)
        .map(|r| serde_json::from_slice(&r.body).expect("json request body"))
        .collect()
}

// spec: content-resolution/ambiguous-query-is-resolved-by-llm-ranking-over-the-merged-list
#[tokio::test]
async fn ambiguous_query_sends_only_plausible_titles_to_the_default_model_and_plays_the_llm_pick_logged_as_llm_ranked(
) {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    // The default model is what is under test, so no override may leak in.
    let _model = UnsetVar::new("RADIOBOX_VOICE_MODEL");

    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": {"role": "assistant", "content": "{\"index\": 1, \"reason\": \"the stats spin-off\"}"},
            "done": true
        })))
        .mount(&ollama)
        .await;
    env.set("OLLAMA_BASE_URL", &ollama.uri());

    // The merged list in resolver order: the below-floor candidate first, so
    // only the plausibility filter keeps it out of the prompt. The two plausible
    // ones (0.7 and 0.6, both over MIN_PLAUSIBLE 0.4) are 0.1 apart, under the
    // 0.3 margin, so no single candidate is a deterministic clear match.
    let basic = contract("resolve-candidates/basic");
    let below_floor = basic["candidates"][0]
        .clone()
        .with_field("programme_id", json!("b006qnx3"))
        .with_field("title", json!("Saturday Kitchen"))
        .with_field("href", json!("https://www.bbc.co.uk/programmes/b006qnx3"))
        .with_field("score", json!(0.1));
    let top = basic["candidates"][0].clone().with_field("score", json!(0.7));
    let second = basic["candidates"][1]
        .clone()
        .with_field("score", json!(0.6));

    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            basic.with_field("candidates", json!([below_floor, second, top])),
        ))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
        )
        .mount(&resolver)
        .await;

    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    // `#[tokio::test]` is a current-thread runtime, so the orchestrator task
    // spawned below is polled on this thread and logs into this subscriber.
    let sub_guard = tracing::subscriber::set_default(subscriber);
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({ "name": "more or less", "heard_text": "play more or less" }),
    )
    .await;
    drop(sub_guard);
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();

    // A single ranking prompt, to the default model.
    let prompts = received_bodies(&ollama, "/api/chat").await;
    assert_eq!(prompts.len(), 1, "exactly one ranking prompt: {prompts:?}");
    let prompt = &prompts[0];
    assert_eq!(prompt["model"], json!("gemma4:e4b-nvfp4"));

    // It asks for { index: int | null, reason }.
    let system = prompt["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("`index`"), "asks for index: {system}");
    assert!(system.contains("`reason`"), "asks for reason: {system}");
    assert!(system.contains("null"), "allows a null index: {system}");

    // Over the plausible candidates only, highest score first, as bare titles.
    let user = prompt["messages"][1]["content"].as_str().unwrap();
    assert_eq!(
        user,
        "Query: more or less\nCandidates:\n0: More or Less\n1: More or Less: Behind the Stats"
    );
    let whole = prompt.to_string();
    assert!(!whole.contains("Saturday Kitchen"), "below-floor candidate leaked: {whole}");
    assert!(!whole.to_lowercase().contains("phonetic"), "phonetic flag leaked: {whole}");
    assert!(!whole.to_lowercase().contains("tier"), "tier annotation leaked: {whole}");

    // The in-range pick (subset index 1) is the candidate played.
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let plays = received_bodies(&resolver, "/play/chosen").await;
    assert_eq!(plays.len(), 1, "one play: {plays:?}");
    assert_eq!(plays[0]["programme_id"], json!("b00snr0w"));

    // Logged as llm_ranked with the chosen index and the model's reason.
    let line = logs
        .lines()
        .find(|l| l.contains("on-demand ranked: candidate selected"))
        .unwrap_or_else(|| panic!("no candidate-selected line in: {logs}"));
    assert!(line.contains("rank_path=\"llm_ranked\""), "{line}");
    assert!(line.contains("chosen_index=1"), "{line}");
    assert!(line.contains("chosen_programme_id=b00snr0w"), "{line}");
    assert!(line.contains("llm_reason=Some(\"the stats spin-off\")"), "{line}");
}
