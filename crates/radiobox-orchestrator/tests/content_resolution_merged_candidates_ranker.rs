//! content-resolution: what the orchestrator does with the resolver's merged
//! on-demand candidate list.
//!
//! - A one-token subset match ("today" vs "Farming Today", canonical score 0.5)
//!   is never deterministic-cleared: it goes to the LLM ranker.
//! - The server-side tier annotation (`source: tier1|tier3`) carried on each
//!   candidate is not serialised into the ranker prompt.
//!
//! Every resolver body comes from a generated contract
//! (`resolve-candidates/basic`, varied per case; `play-chosen/tier1-by-pid`;
//! `state/playing-on-demand`).

use std::sync::{Arc, Mutex, OnceLock};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::config::{Config, SubsystemConfig};
use radiobox_orchestrator::http;
use radiobox_orchestrator::ranking::{self, Candidate, RankDecision, Thresholds};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

struct TestServer {
    base_url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn spawn_server(router: Router) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr = listener.local_addr().expect("listener addr");
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve router");
    });
    TestServer {
        base_url: format!("http://{addr}"),
        task,
    }
}

fn lock_env() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct EnvGuard {
    prev: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    fn set(&mut self, key: &str, value: &str) {
        self.prev.push((key.to_string(), std::env::var(key).ok()));
        std::env::set_var(key, value);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.prev.drain(..).rev() {
            match value {
                Some(v) => std::env::set_var(&key, v),
                None => std::env::remove_var(&key),
            }
        }
    }
}

/// The `resolve-candidates/basic` contract body with its candidate list
/// replaced by `candidates`.
fn candidates_body(query: &str, candidates: Vec<Value>) -> Value {
    contract("resolve-candidates/basic")
        .with_field("query", json!(query))
        .with_field("candidates", Value::Array(candidates))
}

fn contract_candidate(index: usize) -> Value {
    contract("resolve-candidates/basic")["candidates"][index].clone()
}

async fn spawn_resolver_stub(body: Value) -> TestServer {
    let body = Arc::new(body);
    let router = Router::new()
        .route(
            "/resolve/candidates",
            post(move |Json(_b): Json<Value>| {
                let body = body.clone();
                async move { Json((*body).clone()) }
            }),
        )
        .route(
            "/play/chosen",
            post(|| async { Json(contract("play-chosen/tier1-by-pid")) }),
        )
        .route(
            "/state",
            get(|| async { Json(contract("state/playing-on-demand")) }),
        );
    spawn_server(router).await
}

async fn spawn_capturing_ollama_stub() -> (TestServer, Arc<Mutex<Option<Value>>>) {
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let sink = captured.clone();
    let router = Router::new()
        .route(
            "/api/chat",
            post(move |Json(payload): Json<Value>| {
                let sink = sink.clone();
                async move {
                    *sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(payload);
                    Json(json!({
                        "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"closest match\"}"},
                        "done": true
                    }))
                }
            }),
        )
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }));
    (spawn_server(router).await, captured)
}

async fn spawn_orchestrator(resolver_url: String) -> TestServer {
    let mut cfg = Config {
        resolver_url,
        dry_run: false,
        tts_url: "http://127.0.0.1:8091".to_string(),
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer.json"),
        satellite_url: "http://127.0.0.1:8081".to_string(),
        timers_enabled: true,
        asr_url: "http://127.0.0.1:1".to_string(),
        asr_timeout_ms: 500,
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        ..Config::test_default()
    };
    let env = SubsystemConfig::from_env();
    cfg.subsystems.on_demand_ranking = env.on_demand_ranking;
    cfg.subsystems.rank_thresholds = env.rank_thresholds;
    cfg.subsystems.ollama_base_url = env.ollama_base_url;
    let state = ServerState::new(cfg).expect("server state");
    spawn_server(http::router(state)).await
}

async fn post_play_audio(base_url: &str, name: &str) -> (StatusCode, Value) {
    let resp = reqwest::Client::new()
        .post(format!("{base_url}/mcp/tools/play_audio"))
        .json(&json!({ "name": name, "heard_text": format!("play {name}") }))
        .send()
        .await
        .expect("mcp request");
    let status = resp.status();
    let body = resp.json::<Value>().await.expect("mcp json body");
    (status, body)
}

/// Drive one ranked on-demand turn and return the ranker request, if any.
async fn ranker_request_for(name: &str, body: Value) -> (StatusCode, Value, Option<Value>) {
    let resolver = spawn_resolver_stub(body).await;
    let (ollama, captured) = spawn_capturing_ollama_stub().await;
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;
    let (status, resp) = post_play_audio(&orchestrator.base_url, name).await;
    let request = captured.lock().unwrap_or_else(|e| e.into_inner()).clone();
    (status, resp, request)
}

fn prompt_of(request: &Value) -> String {
    request
        .get("messages")
        .and_then(Value::as_array)
        .expect("messages array")
        .iter()
        .filter_map(|m| m.get("content").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The resolver's 0.5 subset score for "today" vs "Farming Today" sits below
/// the orchestrator's `HIGH_CONFIDENCE`, so even as the ONLY candidate (an
/// unbeatable margin) it is never deterministic-cleared: `select` hands it to
/// the LLM, and a real turn calls the ranker for it.
// spec: content-resolution/subset-match-stays-blocked-from-the-auto-play-band
#[tokio::test]
async fn subset_match_today_vs_farming_today_is_not_deterministic_cleared() {
    let _guard = lock_env();

    let farming_today = contract_candidate(0)
        .with_field("programme_id", json!("b006qj8q"))
        .with_field("title", json!("Farming Today"))
        .with_field("href", json!("https://www.bbc.co.uk/programmes/b006qj8q"))
        .with_field("source", json!("tier1"))
        .with_field("score", json!(0.5));

    let parsed: Candidate = serde_json::from_value(farming_today.clone()).expect("candidate");
    assert!(parsed.score_or_zero() < Thresholds::default().high_confidence);
    let decision = ranking::select(&[parsed], &Thresholds::default());
    assert!(
        !matches!(decision, RankDecision::DeterministicClear(_)),
        "a 0.5 subset match must not be deterministic-cleared: {decision:?}"
    );

    let (_status, resp, request) =
        ranker_request_for("today", candidates_body("today", vec![farming_today])).await;
    let request = request.unwrap_or_else(|| {
        panic!("the subset match must go to the LLM ranker, not the fast path; response: {resp}")
    });
    assert!(prompt_of(&request).contains("Farming Today"));
}

/// Each merged candidate carries a `source` tier annotation; the ranker judges
/// titles only, so neither the field nor its values reach the prompt.
// spec: content-resolution/on-demand-audio-runs-tier-1-and-tier-3-in-parallel-and-merges-candidates
#[tokio::test]
async fn ranker_prompt_never_mentions_the_tier_annotation() {
    let _guard = lock_env();

    // Scores close together so the turn is LLM-ranked, not fast-pathed.
    let tier1 = contract_candidate(0).with_field("score", json!(0.6));
    let tier3 = contract_candidate(1).with_field("score", json!(0.55));
    assert_eq!(tier1["source"], json!("tier1"));
    assert_eq!(tier3["source"], json!("tier3"));

    let (_status, resp, request) =
        ranker_request_for("more or less", candidates_body("more or less", vec![tier1, tier3])).await;
    let request = request.unwrap_or_else(|| panic!("the ranker must have been called; response: {resp}"));
    let prompt = prompt_of(&request).to_lowercase();

    assert!(
        prompt.contains("more or less: behind the stats"),
        "sanity: candidate titles should be in the prompt:\n{prompt}"
    );
    for token in ["tier1", "tier3", "tier", "\"source\"", "source:"] {
        assert!(
            !prompt.contains(token),
            "the tier annotation leaked into the ranker prompt ({token:?}):\n{prompt}"
        );
    }
}
