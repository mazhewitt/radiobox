//! "Low-confidence on-demand match is treated as not-found", end to end
//! against a contract-shaped resolver stub and a stub Ollama ranker:
//!
//! - every no-playable-choice outcome of the ranking (empty list, LLM
//!   `{ "index": null }`, out-of-range LLM index, and a populated set where
//!   nothing clears `MIN_PLAUSIBLE`) refuses as HTTP 404 `unknown_entity`,
//!   plays nothing and logs its `rank_path`; the below-floor set reaches the
//!   LLM rather than being refused on the token-overlap score alone;
//! - an offered confirmation is not a refusal: the voice turn answers 200 with
//!   the window open and logs `rank_path="llm_ranked"` with its
//!   `confirm_trigger`; when the window closes unanswered (the satellite's
//!   silent-timeout `/listening/cancel`) nothing is played or said and no
//!   further rank line appears; a reply after that is handled as an ordinary
//!   utterance (no `follow_up` marker);
//! - a reply whose resolution outlasts the window's deadline answers HTTP 200
//!   with `follow_up: "expired"` and leaves the window closed.
//!
//! The Ollama-unreachable refusal (`fallback_low_confidence`) is proven in
//! `content_resolution_ollama_unreachable.rs`.
//!
//! Own test binary because the tests install a log-capturing subscriber.

mod mcp_contract_common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{
    json_post, lock_env, multipart_listen, multipart_listen_with_source,
    spawn_orchestrator_with_dry_run, spawn_server, EnvGuard,
};
use radiobox_orchestrator::config::{Config, SubsystemConfig};
use radiobox_orchestrator::conversation::ClarificationKind;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;

/// Text only the ranker's system prompt carries, so routing calls to the same
/// Ollama stub fall through unmatched instead of receiving a ranking answer.
const RANKER_PROMPT_MARKER: &str = "You are a BBC audio assistant";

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

impl Captured {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn subscriber_into(logs: &Captured) -> impl tracing::Subscriber + Send + Sync {
    tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish()
}

fn rank_lines(logs: &str) -> Vec<&str> {
    logs.lines()
        .filter(|l| l.contains("on-demand ranked"))
        .collect()
}

/// The two contract candidates with the given scores (and the first one's
/// `phonetic` flag); their gap stays under the default margin so the
/// deterministic path never clears.
fn candidates(top: f64, second: f64, top_phonetic: bool) -> Value {
    let basic = contract("resolve-candidates/basic");
    let first = basic["candidates"][0]
        .clone()
        .with_field("score", json!(top))
        .with_field("phonetic", json!(top_phonetic));
    let other = basic["candidates"][1]
        .clone()
        .with_field("score", json!(second));
    json!([first, other])
}

/// Resolver stub answering `/resolve/candidates` with `list`; every play
/// route is mounted `.expect(0)`, so `verify()` fails if anything is played.
async fn resolver_with(list: Value) -> MockServer {
    let resolver = MockServer::start().await;
    let basic = contract("resolve-candidates/basic");
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(basic.with_field("candidates", list)))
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
    resolver
}

/// Ollama stub whose ranker call answers with `content`; the number of ranker
/// calls is checked by the caller through `received_requests`.
async fn ollama_ranking(content: &str) -> MockServer {
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_string_contains(RANKER_PROMPT_MARKER))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": {"role": "assistant", "content": content},
            "done": true
        })))
        .mount(&ollama)
        .await;
    ollama
}

async fn ranker_calls(ollama: &MockServer) -> usize {
    ollama
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| String::from_utf8_lossy(&r.body).contains(RANKER_PROMPT_MARKER))
        .count()
}

struct RefusalCase {
    label: &'static str,
    list: Value,
    llm_content: &'static str,
    expect_ranker_called: bool,
    rank_path: &'static str,
}

// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
#[tokio::test]
async fn every_no_playable_ranking_refuses_as_unknown_entity_plays_nothing_and_logs_its_rank_path(
) {
    let _guard = lock_env();
    let cases = [
        RefusalCase {
            label: "empty candidate list",
            list: json!([]),
            llm_content: "{\"index\": 0, \"reason\": \"must not be asked\"}",
            expect_ranker_called: false,
            rank_path: "rank_path=\"low_confidence\"",
        },
        RefusalCase {
            label: "LLM returns null",
            list: candidates(0.7, 0.6, false),
            llm_content: "{\"index\": null, \"reason\": \"none match\"}",
            expect_ranker_called: true,
            rank_path: "rank_path=\"llm_none\"",
        },
        RefusalCase {
            label: "LLM returns an out-of-range index",
            list: candidates(0.7, 0.6, false),
            llm_content: "{\"index\": 99, \"reason\": \"out of range\"}",
            expect_ranker_called: true,
            rank_path: "rank_path=\"llm_invalid\"",
        },
        RefusalCase {
            label: "LLM returns malformed output",
            list: candidates(0.7, 0.6, false),
            llm_content: "not json at all",
            expect_ranker_called: true,
            rank_path: "rank_path=\"llm_invalid\"",
        },
        // Populated, nothing above MIN_PLAUSIBLE (0.4): the score alone must
        // not refuse it — it goes to the LLM, whose decline is what refuses.
        RefusalCase {
            label: "populated set below MIN_PLAUSIBLE",
            list: candidates(0.2, 0.1, false),
            llm_content: "{\"index\": null, \"reason\": \"none match\"}",
            expect_ranker_called: true,
            rank_path: "rank_path=\"llm_none\" below_min_plausible=true",
        },
    ];

    for case in cases {
        let mut env = EnvGuard::default();
        env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
        let ollama = ollama_ranking(case.llm_content).await;
        env.set("OLLAMA_BASE_URL", &ollama.uri());
        let resolver = resolver_with(case.list).await;

        let logs = Captured::default();
        // `#[tokio::test]` is current-thread, so the spawned orchestrator logs
        // into this subscriber.
        let sub_guard = tracing::subscriber::set_default(subscriber_into(&logs));
        let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
        let (status, body) = json_post(
            &orchestrator.base_url,
            "/mcp/tools/play_audio",
            json!({ "name": "more or less", "heard_text": "play more or less" }),
        )
        .await;
        drop(sub_guard);
        let logs = logs.text();
        let label = case.label;

        assert_eq!(status, StatusCode::NOT_FOUND, "{label}: {body}");
        assert_eq!(body["ok"], json!(false), "{label}: {body}");
        assert_eq!(body["error"]["kind"], json!("unknown_entity"), "{label}: {body}");
        // No best guess: every play route is `.expect(0)`.
        resolver.verify().await;

        let calls = ranker_calls(&ollama).await;
        assert_eq!(
            calls > 0,
            case.expect_ranker_called,
            "{label}: ranker calls = {calls}"
        );
        let lines = rank_lines(&logs);
        assert_eq!(lines.len(), 1, "{label}: {logs}");
        assert!(lines[0].contains(case.rank_path), "{label}: {}", lines[0]);
        assert!(!logs.contains("fallback_deterministic"), "{label}: {logs}");
        assert!(!lines[0].contains("confirm_trigger"), "{label}: {}", lines[0]);
    }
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


/// Text only the follow-up decider's system prompt carries.
const DECIDER_PROMPT_MARKER: &str = "You are deciding how to handle a short reply";

/// `resolver_with` plus the `/pause` a wake (`/listening/start`) forwards.
async fn resolver_for_window(list: Value) -> MockServer {
    let resolver = resolver_with(list).await;
    Mock::given(method("POST"))
        .and(path("/pause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    resolver
}

async fn candidate_calls(resolver: &MockServer) -> usize {
    resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/resolve/candidates")
        .count()
}

/// Stands in for both the TTS server and the satellite: answers every request
/// 200 and records it, so anything the orchestrator says is countable.
async fn speech_sink() -> MockServer {
    let sink = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"success": true, "duration_ms": 1})),
        )
        .mount(&sink)
        .await;
    sink
}

async fn said(speech: &MockServer) -> usize {
    speech.received_requests().await.unwrap_or_default().len()
}

/// Orchestrator state ranking on-demand candidates through the env-configured
/// Ollama stub, with every utterance transcribed as "play the news".
async fn window_state(resolver: &MockServer, speech: &MockServer) -> Arc<ServerState> {
    let mut cfg = Config {
        resolver_url: resolver.uri(),
        dry_run: false,
        tts_url: speech.uri(),
        tts_enabled: true,
        satellite_url: speech.uri(),
        asr_url: spawn_asr_stub("play the news").await,
        asr_timeout_ms: 2_000,
        ..Config::test_default()
    };
    let subsystems = SubsystemConfig::from_env();
    cfg.subsystems.on_demand_ranking = subsystems.on_demand_ranking;
    cfg.subsystems.rank_thresholds = subsystems.rank_thresholds;
    cfg.subsystems.ollama_base_url = subsystems.ollama_base_url;
    ServerState::new(cfg).expect("server state")
}

async fn wake(base_url: &str) -> u64 {
    let (status, body) = json_post(base_url, "/listening/start", json!({})).await;
    assert_eq!(status, StatusCode::OK, "listening/start: {body}");
    body["result"]["listen_token"]
        .as_u64()
        .unwrap_or_else(|| panic!("listen_token: {body}"))
}

async fn listen_with_token(base_url: &str, token: u64) -> (StatusCode, Value) {
    let part = reqwest::multipart::Part::bytes(b"RIFFfakeWAVE".to_vec())
        .file_name("sample.wav")
        .mime_str("audio/wav")
        .expect("wav mime");
    let form = reqwest::multipart::Form::new()
        .part("file", part)
        .text("source", "wakeword")
        .text("listen_token", token.to_string());
    let response = reqwest::Client::new()
        .post(format!("{base_url}/listen"))
        .multipart(form)
        .send()
        .await
        .expect("listen response");
    let status = response.status();
    (status, response.json::<Value>().await.expect("listen json body"))
}

/// The offering turn: answers 200 with a `pick_from` window open, and its one
/// rank line keeps `llm_ranked` with `confirm_trigger="phonetic"`.
async fn assert_offered(
    state: &Arc<ServerState>,
    status: StatusCode,
    body: &Value,
    logs: &Captured,
    ollama: &MockServer,
) -> Instant {
    assert_eq!(status, StatusCode::OK, "an offer is not a refusal: {body}");
    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(body["result"]["kind"], json!("pick_from"), "body: {body}");
    assert_eq!(body["result"]["expecting_followup"], json!(true), "body: {body}");
    let (window, deadline) = state
        .conversation
        .live_follow_up()
        .await
        .expect("the offering turn leaves the follow-up window open");
    assert_eq!(window.kind, ClarificationKind::PickFrom);
    assert!(ranker_calls(ollama).await > 0, "the LLM ranked this turn");

    let after_offer = logs.text();
    let lines = rank_lines(&after_offer);
    assert_eq!(lines.len(), 1, "{after_offer}");
    assert!(lines[0].contains("candidate selected"), "{}", lines[0]);
    assert!(lines[0].contains("rank_path=\"llm_ranked\""), "{}", lines[0]);
    assert!(lines[0].contains("confirm_trigger=\"phonetic\""), "{}", lines[0]);
    deadline
}

// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
#[tokio::test]
async fn a_phonetic_confirmation_cancelled_unanswered_plays_and_says_nothing_more_and_a_late_reply_is_ordinary(
) {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    let ollama = ollama_ranking("{\"index\": 0, \"reason\": \"closest match\"}").await;
    env.set("OLLAMA_BASE_URL", &ollama.uri());

    // Both plausible, gap under the margin: the LLM ranks, picks the
    // sound-alike, and the turn asks instead of playing.
    let resolver = resolver_for_window(candidates(0.7, 0.6, true)).await;
    let speech = speech_sink().await;
    let state = window_state(&resolver, &speech).await;

    let logs = Captured::default();
    let sub_guard = tracing::subscriber::set_default(subscriber_into(&logs));
    let orchestrator = spawn_server(router(state.clone())).await;
    let base = orchestrator.base_url.as_str();

    // ── The offering turn, under a wake's listen token. ──────────────────────
    let token = wake(base).await;
    let (status, body) = listen_with_token(base, token).await;
    assert_offered(&state, status, &body, &logs, &ollama).await;
    let spoken = said(&speech).await;
    assert!(spoken > 0, "the offering turn speaks its question");

    // ── The window closes unanswered: the satellite's silent-timeout cancel. ─
    let (status, cancelled) =
        json_post(base, "/listening/cancel", json!({ "token": token })).await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled, json!({}), "the close carries no response of its own");
    assert!(!state.conversation.is_awaiting_follow_up().await, "window still open");
    assert!(state.conversation.pending().await.is_none(), "window still pending");
    let after_close = logs.text();
    assert_eq!(
        rank_lines(&after_close).len(),
        1,
        "the close produced a further rank line: {after_close}"
    );
    assert!(!after_close.contains("refused as unknown_entity"), "{after_close}");
    assert_eq!(said(&speech).await, spoken, "the close said something");
    assert_eq!(candidate_calls(&resolver).await, 1, "the close re-resolved");
    // Nothing played as a best guess: every play route is `.expect(0)`.
    resolver.verify().await;

    // ── A reply after the window is gone is an ordinary utterance. ───────────
    let (status, late) =
        multipart_listen_with_source(base, b"RIFFfakeWAVE", "follow_up").await;
    drop(sub_guard);
    assert_eq!(status, StatusCode::OK, "body: {late}");
    assert!(
        late["result"]["follow_up"].is_null(),
        "a reply after the window closed was treated as a window reply: {late}"
    );
    // Ordinary handling re-runs the request from scratch: a fresh resolve, a
    // fresh ranking and a fresh question, never an answer to the dead window.
    assert_eq!(late["result"]["kind"], json!("pick_from"), "body: {late}");
    assert_eq!(candidate_calls(&resolver).await, 2, "the late reply was not re-resolved");
    let after_reply = logs.text();
    assert_eq!(rank_lines(&after_reply).len(), 2, "{after_reply}");

    resolver.verify().await;
}

// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
#[tokio::test]
async fn a_reply_whose_resolution_outlasts_the_confirmation_window_answers_expired_and_closes_it(
) {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    let ollama = ollama_ranking("{\"index\": 0, \"reason\": \"closest match\"}").await;
    env.set("OLLAMA_BASE_URL", &ollama.uri());
    let resolver = resolver_for_window(candidates(0.7, 0.6, true)).await;
    let speech = speech_sink().await;
    let state = window_state(&resolver, &speech).await;

    let logs = Captured::default();
    let sub_guard = tracing::subscriber::set_default(subscriber_into(&logs));
    let orchestrator = spawn_server(router(state.clone())).await;
    let base = orchestrator.base_url.as_str();

    // No wake, so no listen token and no watchdog: the only closer left is
    // the reply's own resolution.
    let (status, body) = multipart_listen(base, b"RIFFfakeWAVE").await;
    let deadline = assert_offered(&state, status, &body, &logs, &ollama).await;

    // The decider answers only after the window's deadline has passed, and
    // with output it cannot parse, so the reply is discarded (fail-safe)
    // rather than run: the resolution that ends past the deadline.
    let late_by = deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_string_contains(DECIDER_PROMPT_MARKER))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({
                    "message": {"role": "assistant", "content": "mumble"},
                    "done": true
                }))
                .set_delay(late_by),
        )
        .mount(&ollama)
        .await;

    let (status, reply) =
        multipart_listen_with_source(base, b"RIFFfakeWAVE", "follow_up").await;
    drop(sub_guard);
    let decider_calls = ollama
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| String::from_utf8_lossy(&r.body).contains(DECIDER_PROMPT_MARKER))
        .count();
    assert_eq!(decider_calls, 1, "the reply was resolved against the live window");
    assert!(Instant::now() > deadline, "the window outlived the resolution");

    assert_eq!(status, StatusCode::OK, "body: {reply}");
    assert_eq!(reply["ok"], json!(true), "body: {reply}");
    assert_eq!(reply["result"]["follow_up"], json!("expired"), "body: {reply}");
    assert!(reply["result"]["expecting_followup"].is_null(), "no re-arm: {reply}");
    assert!(!state.conversation.is_awaiting_follow_up().await, "window still open");
    assert!(state.conversation.pending().await.is_none(), "window still pending");
    let after = logs.text();
    assert_eq!(rank_lines(&after).len(), 1, "{after}");
    assert_eq!(candidate_calls(&resolver).await, 1, "the reply was re-resolved");
    resolver.verify().await;
}
