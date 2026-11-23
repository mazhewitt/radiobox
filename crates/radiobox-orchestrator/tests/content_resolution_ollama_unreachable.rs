//! On-demand ranking when Ollama is unreachable, driven end to end against a
//! contract-shaped resolver stub and a refused Ollama port: nothing is
//! played, the `rank_path` log line carries the Ollama failure reason, the
//! MCP surface (which cannot ask) refuses, and a first-hop voice turn (which
//! can) opens a `PickFrom` window over the plausible candidates.
//!
//! Own test binary because the tests install a log-capturing subscriber.

mod mcp_contract_common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{
    json_post, lock_env, multipart_listen, spawn_orchestrator_with_dry_run, spawn_server,
    EnvGuard,
};
use radiobox_orchestrator::config::{Config, SubsystemConfig};
use radiobox_orchestrator::conversation::ClarificationKind;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;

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

/// Two candidates from the contract with the given scores; the gap between
/// them stays under the default margin so the deterministic path never clears.
async fn mock_candidates(resolver: &MockServer, top: f64, second: f64) {
    let basic = contract("resolve-candidates/basic");
    let first = basic["candidates"][0].clone().with_field("score", json!(top));
    let other = basic["candidates"][1]
        .clone()
        .with_field("score", json!(second));
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(basic.with_field("candidates", json!([first, other]))),
        )
        .mount(resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(resolver)
        .await;
    for route in ["/play/chosen", "/play", "/resolve/chosen"] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
            )
            .expect(0)
            .mount(resolver)
            .await;
    }
}

/// Runs one `play_audio` turn with Ollama refused, capturing the logs.
async fn play_with_ollama_down(top: f64, second: f64) -> (StatusCode, Value, String) {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    // Port 1 is privileged and always refused.
    env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let resolver = MockServer::start().await;
    mock_candidates(&resolver, top, second).await;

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

    // Verifies the `.expect(0)` play mocks: nothing was played.
    resolver.verify().await;
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    (status, body, text)
}

fn rank_line<'a>(logs: &'a str, rank_path: &str) -> &'a str {
    logs.lines()
        .find(|l| l.contains("on-demand ranked") && l.contains(rank_path))
        .unwrap_or_else(|| panic!("no on-demand ranked line with {rank_path} in: {logs}"))
}

// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/ollama-unreachable-does-not-fall-back-to-a-deterministic-first-pick
#[tokio::test]
async fn ollama_unreachable_with_a_plausible_candidate_plays_nothing_and_logs_fallback_no_opinion_with_the_reason(
) {
    // Both above MIN_PLAUSIBLE (0.4), gap 0.1 under the 0.3 margin.
    let (status, body, logs) = play_with_ollama_down(0.7, 0.6).await;

    // The MCP surface cannot ask, so the Ambiguous verdict surfaces as a
    // refusal rather than a played best guess.
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(body["error"]["kind"], Value::String("unknown_entity".into()));

    let line = rank_line(&logs, "fallback_no_opinion");
    assert!(line.contains("below_min_plausible=false"), "{line}");
    assert!(line.contains("confirm_trigger=\"no_opinion\""), "{line}");
    assert!(line.contains("ollama_err=Some("), "failure reason missing: {line}");
    assert!(!logs.contains("fallback_deterministic"), "{logs}");
}

// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/ollama-unreachable-with-nothing-plausible-is-refused
#[tokio::test]
async fn ollama_unreachable_with_nothing_plausible_refuses_as_unknown_entity_and_logs_fallback_low_confidence_with_the_reason(
) {
    // Both below MIN_PLAUSIBLE (0.4).
    let (status, body, logs) = play_with_ollama_down(0.2, 0.1).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(body["error"]["kind"], Value::String("unknown_entity".into()));

    let line = rank_line(&logs, "fallback_low_confidence");
    assert!(line.contains("refused as unknown_entity"), "{line}");
    assert!(line.contains("below_min_plausible=true"), "{line}");
    assert!(line.contains("ollama_err=Some("), "failure reason missing: {line}");
}

struct StubAsr {
    transcript: &'static str,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

// spec: content-resolution/ollama-unreachable-does-not-fall-back-to-a-deterministic-first-pick
#[tokio::test]
async fn ollama_unreachable_on_a_voice_turn_plays_nothing_and_asks_pick_from_over_the_plausible_candidates_highest_score_first(
) {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    env.set("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    // Listed lowest score first, so the offered order can only come from the
    // scores. Both above MIN_PLAUSIBLE (0.4), gap 0.1 under the 0.3 margin.
    let basic = contract("resolve-candidates/basic");
    let top = basic["candidates"][0].clone().with_field("score", json!(0.7));
    let second = basic["candidates"][1]
        .clone()
        .with_field("score", json!(0.6));
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(basic.with_field("candidates", json!([second, top]))),
        )
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    for route in ["/play/chosen", "/play", "/resolve/chosen"] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
            )
            .expect(0)
            .mount(&resolver)
            .await;
    }

    let mut cfg = Config {
        resolver_url: resolver.uri(),
        dry_run: false,
        tts_url: "http://127.0.0.1:1".to_string(),
        tts_enabled: false,
        satellite_url: "http://127.0.0.1:1".to_string(),
        asr_url: spawn_asr_stub("play the news").await,
        asr_timeout_ms: 2_000,
        ..Config::test_default()
    };
    let subsystems = SubsystemConfig::from_env();
    cfg.subsystems.on_demand_ranking = subsystems.on_demand_ranking;
    cfg.subsystems.rank_thresholds = subsystems.rank_thresholds;
    cfg.subsystems.ollama_base_url = subsystems.ollama_base_url;
    let state = ServerState::new(cfg).expect("server state");

    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    let sub_guard = tracing::subscriber::set_default(subscriber);
    let orchestrator = spawn_server(router(state.clone())).await;
    let (status, body) = multipart_listen(&orchestrator.base_url, b"RIFFfakeWAVE").await;
    drop(sub_guard);
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();

    // Not played: no play route was called.
    resolver.verify().await;

    // Ambiguous, logged as the no-opinion fallback with the Ollama reason.
    let line = rank_line(&logs, "fallback_no_opinion");
    assert!(line.contains("confirm_trigger=\"no_opinion\""), "{line}");
    assert!(line.contains("ollama_err=Some("), "failure reason missing: {line}");
    assert!(!logs.contains("fallback_deterministic"), "{logs}");

    // Confirmation is sought: the turn asks rather than refusing.
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "body: {body}");
    assert_eq!(body["result"]["kind"], json!("pick_from"), "body: {body}");
    let (window, _deadline) = state
        .conversation
        .live_follow_up()
        .await
        .expect("an ambiguous voice turn opens a follow-up window");
    assert_eq!(window.skill, "bbc");
    assert_eq!(window.kind, ClarificationKind::PickFrom);
    let ids: Vec<&str> = window.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["b006qshd", "b00snr0w"], "highest score first");
    let labels: Vec<&str> = window
        .candidates
        .iter()
        .map(|c| c.label.as_str())
        .collect();
    assert_eq!(labels, vec!["More or Less", "More or Less: Behind the Stats"]);
}
