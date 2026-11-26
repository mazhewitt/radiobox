//! On-demand ranking with `RADIOBOX_RANKER_BACKEND=kev`, end to end (openspec
//! change `kev-ranker`, tasks 5.3, 5.4 and 5.7).
//!
//! Kev is an in-process stub serving a recorded reply from
//! `crates/radiobox-voice/tests/fixtures/kev-ranker/`; the resolver is a
//! contract-shaped wiremock; Ollama is a stub that counts the Gemma ranking
//! requests it receives, which must be zero on every Kev-backend path (design
//! D6: no fallback to Gemma at run time).
//!
//! Own test binary because the tests install a log-capturing subscriber.

mod mcp_contract_common;

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use mcp_contract_common::{
    json_post, lock_env, multipart_listen, multipart_listen_with_source, spawn_server, EnvGuard,
    TestServer,
};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_backend::{KevSettings, RankerBackend};
use radiobox_orchestrator::ranker_bands::RankerBands;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;

// ── Fixture rows ──────────────────────────────────────────────────────────────

/// One recorded Kev call. Never edited; a variation is made in code.
fn fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../radiobox-voice/tests/fixtures/kev-ranker")
        .join(format!("{name}.json"));
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    serde_json::from_str(&raw).expect("fixture JSON")
}

/// "more or less": Kev chose "More or Less: Behind the Stats" at p 0.5515, the
/// ask band.
const MID_BAND: &str = "case10-order2";
/// "pm": Kev chose "PM" at p 0.855, the play band.
const PLAY_BAND: &str = "case00-order0";
/// "nioni.": Kev chose `none` at p 0.789.
const NONE_ROW: &str = "case09-order0";

fn titles(row: &Value) -> Vec<String> {
    row["candidates"]
        .as_array()
        .expect("candidates")
        .iter()
        .map(|t| t.as_str().expect("title").to_string())
        .collect()
}

fn pid(i: usize) -> String {
    format!("kev0000{i}")
}

/// The row's candidates as a `/resolve/candidates` body (contract-shaped),
/// scored in the row's order so the ranker sees them in that order. Scores
/// stay under `HIGH_CONFIDENCE` so nothing deterministic-clears.
fn resolver_body(row: &Value, scores: &[f64]) -> Value {
    let basic = contract("resolve-candidates/basic");
    let template = basic["candidates"][0].clone();
    let candidates: Vec<Value> = titles(row)
        .iter()
        .zip(scores)
        .enumerate()
        .map(|(i, (title, score))| {
            template
                .clone()
                .with_field("programme_id", json!(pid(i)))
                .with_field("title", json!(title))
                .with_field("score", json!(score))
        })
        .collect();
    basic
        .with_field("query", row["query"].clone())
        .with_field("candidates", json!(candidates))
}

const PLAUSIBLE: [f64; 4] = [0.8, 0.7, 0.6, 0.5];
const IMPLAUSIBLE: [f64; 4] = [0.3, 0.2, 0.1, 0.05];

// ── Stubs ─────────────────────────────────────────────────────────────────────

enum KevReply {
    /// Serve this body with 200.
    Body(Value),
    /// Nothing listens on the port.
    Unreachable,
}

/// A Kev stub on `/v1/systemone`, counting requests.
async fn spawn_kev(reply: KevReply) -> (String, Arc<AtomicUsize>, Option<TestServer>) {
    let calls = Arc::new(AtomicUsize::new(0));
    match reply {
        KevReply::Unreachable => ("http://127.0.0.1:1".to_string(), calls, None),
        KevReply::Body(body) => {
            let seen = calls.clone();
            let app = Router::new().route(
                "/v1/systemone",
                post(move || {
                    let seen = seen.clone();
                    let body = body.clone();
                    async move {
                        seen.fetch_add(1, Ordering::SeqCst);
                        Json(body)
                    }
                }),
            );
            let server = spawn_server(app).await;
            (server.base_url.clone(), calls, Some(server))
        }
    }
}

/// The Gemma ranker's system prompt (`radiobox_voice::ranker`), which marks a
/// ranking request among the other `/api/chat` calls.
const GEMMA_RANKER_MARKER: &str = "numbered list of BBC programme titles";

/// An Ollama stub that counts Gemma ranking requests. It answers them with a
/// pick of index 0, so a Gemma call that slipped through would also play.
/// Every other chat (the follow-up decider, the scoped extraction) is answered
/// by `other`.
async fn spawn_ollama(
    other: impl Fn(&Value) -> Value + Clone + Send + Sync + 'static,
) -> (TestServer, Arc<AtomicUsize>) {
    let ranking = Arc::new(AtomicUsize::new(0));
    let seen = ranking.clone();
    let app = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen.clone();
                let other = other.clone();
                async move {
                    if body.to_string().contains(GEMMA_RANKER_MARKER) {
                        seen.fetch_add(1, Ordering::SeqCst);
                        return Json(json!({
                            "message": {"role": "assistant", "content": "{\"index\": 0}"},
                            "done": true
                        }));
                    }
                    Json(other(&body))
                }
            }),
        );
    (spawn_server(app).await, ranking)
}

fn no_other_chat(_: &Value) -> Value {
    json!({ "message": {"role": "assistant", "content": ""}, "done": true })
}

/// Resolver: the row's candidates, idle state, and play routes that record
/// the programme ids they were asked to play.
async fn spawn_resolver(candidates: Value) -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(candidates))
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
            .mount(&resolver)
            .await;
    }
    resolver
}

/// The programme ids the resolver was asked to play.
async fn played(resolver: &MockServer) -> Vec<String> {
    let requests: Vec<Request> = resolver.received_requests().await.unwrap_or_default();
    requests
        .iter()
        .filter(|r| ["/play/chosen", "/play", "/resolve/chosen"].contains(&r.url.path()))
        .map(|r| {
            let body: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            body["programme_id"]
                .as_str()
                .or_else(|| body["name"].as_str())
                .unwrap_or("?")
                .to_string()
        })
        .collect()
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

// ── One turn ──────────────────────────────────────────────────────────────────

/// Which surface the turn arrives on.
#[derive(Clone, Copy, Debug)]
enum Surface {
    Listen,
    Say,
    Mcp,
}

struct Turn {
    status: StatusCode,
    body: Value,
    state: Arc<ServerState>,
    played: Vec<String>,
    kev_calls: usize,
    gemma_calls: usize,
    logs: String,
}

fn kev_config(url: &str) -> RankerBackend {
    RankerBackend::Kev(KevSettings {
        url: url.to_string(),
        timeout: Duration::from_millis(1000),
        bands: RankerBands::default(),
        temperature: 2.41,
    })
}

async fn base_config(resolver: &MockServer, ollama: &TestServer, asr: &'static str) -> Config {
    let mut cfg = Config {
        resolver_url: resolver.uri(),
        dry_run: false,
        tts_url: "http://127.0.0.1:1".to_string(),
        tts_enabled: false,
        satellite_url: "http://127.0.0.1:1".to_string(),
        asr_url: spawn_asr_stub(asr).await,
        asr_timeout_ms: 2_000,
        ..Config::test_default()
    };
    cfg.subsystems.on_demand_ranking = true;
    cfg.subsystems.ollama_base_url = ollama.base_url.clone();
    cfg
}

/// Run one on-demand turn with the Kev backend. The caller holds the env lock.
async fn kev_turn(surface: Surface, candidates: Value, kev: KevReply) -> Turn {
    turn_with(surface, candidates, Some(kev)).await
}

/// `kev: None` runs the turn on the default (Gemma) backend.
async fn turn_with(surface: Surface, candidates: Value, kev: Option<KevReply>) -> Turn {
    let resolver = spawn_resolver(candidates).await;
    let (ollama, gemma_calls) = spawn_ollama(no_other_chat).await;
    // The Gemma ranker reads `OLLAMA_BASE_URL` per call: point it at the
    // counting stub, so a Gemma call on this path cannot go unseen.
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let kev_backend = kev.is_some();
    let (kev_url, kev_calls, _kev_server) = spawn_kev(kev.unwrap_or(KevReply::Unreachable)).await;

    let mut cfg = base_config(&resolver, &ollama, "play the news").await;
    if kev_backend {
        cfg.subsystems.ranker = kev_config(&kev_url);
    }
    let state = ServerState::new(cfg).expect("server state");

    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    // `#[tokio::test]` is current-thread: the orchestrator task logs here.
    let sub_guard = tracing::subscriber::set_default(subscriber);
    let orchestrator = spawn_server(router(state.clone())).await;
    let (status, body) = match surface {
        Surface::Listen => multipart_listen(&orchestrator.base_url, b"RIFFfakeWAVE").await,
        Surface::Say => {
            json_post(
                &orchestrator.base_url,
                "/say",
                json!({ "text": "play the news" }),
            )
            .await
        }
        Surface::Mcp => {
            json_post(
                &orchestrator.base_url,
                "/mcp/tools/play_audio",
                json!({ "name": "the news", "heard_text": "play the news" }),
            )
            .await
        }
    };
    drop(sub_guard);
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();

    Turn {
        status,
        body,
        state,
        played: played(&resolver).await,
        kev_calls: kev_calls.load(Ordering::SeqCst),
        gemma_calls: gemma_calls.load(Ordering::SeqCst),
        logs,
    }
}

fn rank_line<'a>(logs: &'a str, rank_path: &str) -> &'a str {
    logs.lines()
        .find(|l| l.contains("on-demand ranked") && l.contains(rank_path))
        .unwrap_or_else(|| panic!("no on-demand ranked line with {rank_path} in: {logs}"))
}

#[track_caller]
fn assert_refused(turn: &Turn) {
    assert!(
        turn.played.is_empty(),
        "played {:?}: {}",
        turn.played,
        turn.body
    );
    assert_eq!(
        turn.body["error"]["kind"].as_str(),
        Some("unknown_entity"),
        "status {}: {}",
        turn.status,
        turn.body
    );
}

#[track_caller]
fn assert_no_gemma(turn: &Turn) {
    assert_eq!(
        turn.gemma_calls, 0,
        "the Kev backend must never call the Gemma ranker (design D6)"
    );
}

// ── 5.3: the ask band and an unreachable Kev, per surface ─────────────────────

/// A mid-band pick on a `/listen` turn asks: a `PickFrom` window opens, the
/// prompt names Kev's choice first, and nothing plays.
#[tokio::test]
async fn a_mid_band_pick_on_a_voice_turn_asks_naming_kevs_choice_first() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;

    assert_no_gemma(&turn);
    assert_eq!(turn.kev_calls, 1);
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
    assert_eq!(
        turn.body["result"]["kind"],
        json!("pick_from"),
        "{}",
        turn.body
    );
    let (window, _deadline) = turn
        .state
        .conversation
        .live_follow_up()
        .await
        .expect("an unsure voice turn opens a follow-up window");
    assert_eq!(window.kind, ClarificationKind::PickFrom);
    let labels: Vec<&str> = window.candidates.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "More or Less: Behind the Stats",
            "More Than a Game",
            "Moral Maze"
        ],
        "Kev's choice first, then the rest in score order, at most three"
    );
    assert_eq!(
        window.prompt_spoken,
        "I'm not sure. Did you mean More or Less: Behind the Stats, More Than a Game, or Moral Maze?"
    );
    let line = rank_line(&turn.logs, "llm_ranked");
    assert!(line.contains("confirm_trigger=\"unsure\""), "{line}");
}

/// The same reply on `/say` cannot open a window: refused, nothing plays.
#[tokio::test]
async fn a_mid_band_pick_on_say_is_refused() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Say,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_no_gemma(&turn);
    assert_eq!(turn.kev_calls, 1);
    assert_refused(&turn);
}

/// …nor on the MCP tool surface.
#[tokio::test]
async fn a_mid_band_pick_on_the_mcp_surface_is_refused() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_no_gemma(&turn);
    assert_eq!(turn.kev_calls, 1);
    assert_eq!(turn.status, StatusCode::NOT_FOUND);
    assert_refused(&turn);
}

/// A play-band pick plays on every surface, including the MCP one.
#[tokio::test]
async fn a_play_band_pick_plays_on_the_mcp_surface() {
    let _guard = lock_env();
    let row = fixture(PLAY_BAND);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_no_gemma(&turn);
    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
    assert_eq!(
        turn.played,
        vec![pid(0)],
        "Kev chose PM, the first candidate"
    );
}

/// Kev unreachable with a plausible candidate: no opinion, so a voice turn
/// asks, highest score first. No Gemma call stands in for Kev.
#[tokio::test]
async fn kev_unreachable_with_a_plausible_candidate_asks_on_a_voice_turn() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Unreachable,
    )
    .await;
    assert_no_gemma(&turn);
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(
        turn.body["result"]["kind"],
        json!("pick_from"),
        "{}",
        turn.body
    );
    let (window, _deadline) = turn
        .state
        .conversation
        .live_follow_up()
        .await
        .expect("a no-opinion voice turn opens a follow-up window");
    let ids: Vec<&str> = window.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec![pid(0), pid(1), pid(2)], "highest score first");
    let line = rank_line(&turn.logs, "fallback_no_opinion");
    assert!(line.contains("confirm_trigger=\"no_opinion\""), "{line}");
}

/// Kev unreachable with nothing plausible: refused.
#[tokio::test]
async fn kev_unreachable_with_nothing_plausible_is_refused() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &IMPLAUSIBLE),
        KevReply::Unreachable,
    )
    .await;
    assert_no_gemma(&turn);
    assert_refused(&turn);
    rank_line(&turn.logs, "fallback_low_confidence");
}

/// A malformed reply (Kev names an option that was not offered) is refused as
/// `llm_invalid`. The fixture reply with its `choice` changed in code: no row
/// has this shape.
#[tokio::test]
async fn a_malformed_kev_reply_is_refused_as_llm_invalid() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let mut reply = row["response"].clone();
    reply["answers"]["r"]["choice"] = json!("A Title Nobody Offered");
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(reply),
    )
    .await;
    assert_no_gemma(&turn);
    assert_refused(&turn);
    rank_line(&turn.logs, "llm_invalid");
}

// ── 5.4: the Kev rank events ──────────────────────────────────────────────────

/// Every `rank_path` value the on-demand path may emit: the set the NAS alert
/// and dashboard are written against. Kev adds none (design D3).
const SHIPPED_RANK_PATHS: [&str; 7] = [
    "deterministic_clear",
    "low_confidence",
    "llm_ranked",
    "llm_none",
    "llm_invalid",
    "fallback_no_opinion",
    "fallback_low_confidence",
];

const SHIPPED_CONFIRM_TRIGGERS: [&str; 4] = ["no_opinion", "phonetic", "unsure", "none"];

/// `field="value"` values on the `on-demand ranked` lines.
fn field_values(logs: &str, field: &str) -> Vec<String> {
    let key = format!("{field}=\"");
    logs.lines()
        .filter(|l| l.contains("on-demand ranked"))
        .filter_map(|l| {
            let start = l.find(&key)? + key.len();
            let end = l[start..].find('"')?;
            Some(l[start..start + end].to_string())
        })
        .collect()
}

/// Kev's top probability in a fixture reply, as the client parses it.
fn top_p(reply: &Value) -> f32 {
    let answer = &reply["answers"]["r"];
    let choice = answer["choice"].as_str().expect("choice");
    answer["probabilities"][choice].as_f64().expect("p") as f32
}

#[track_caller]
fn assert_closed_value_sets(logs: &str) {
    for value in field_values(logs, "rank_path") {
        assert!(
            SHIPPED_RANK_PATHS.contains(&value.as_str()),
            "rank_path {value:?}"
        );
    }
    for value in field_values(logs, "confirm_trigger") {
        assert!(
            SHIPPED_CONFIRM_TRIGGERS.contains(&value.as_str()),
            "confirm_trigger {value:?}"
        );
    }
}

/// A Kev answer, on every band, puts `ranker`, `ranker_choice`, `ranker_p` and
/// `ranker_band` on the rank event, selected or refused; `rank_path` stays in
/// the shipped set.
#[tokio::test]
async fn kev_answers_put_the_choice_probability_and_band_on_both_rank_events() {
    let _guard = lock_env();

    // Play band: selected, played.
    let row = fixture(PLAY_BAND);
    let p = top_p(&row["response"]);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(&format!(
            r#"on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id={} chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger="none" ranker="kev" ranker_choice=PM ranker_p={p} ranker_band="play" ollama_err=None query=the news"#,
            pid(0)
        )),
        "{line}"
    );
    assert_closed_value_sets(&turn.logs);

    // Ask band: selected (the selection happened), confirmed as unsure.
    let row = fixture(MID_BAND);
    let p = top_p(&row["response"]);
    assert_eq!(p, 0.5515);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(r#"rank_path="llm_ranked""#)
            && line.contains(r#"confirm_trigger="unsure" ranker="kev" ranker_choice=More or Less: Behind the Stats ranker_p=0.5515 ranker_band="ask" ollama_err=None"#),
        "{line}"
    );
    assert_closed_value_sets(&turn.logs);

    // `none`: refused, no `confirm_trigger`.
    let row = fixture(NONE_ROW);
    let p = top_p(&row["response"]);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &[0.8, 0.7, 0.6]),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    let line = rank_line(&turn.logs, "refused as unknown_entity");
    assert!(
        line.contains(&format!(
            r#"on-demand ranked: refused as unknown_entity rank_path="llm_none" below_min_plausible=false ranker="kev" ranker_choice=none ranker_p={p} ranker_band="refuse" ollama_err=None query=the news"#
        )),
        "{line}"
    );
    assert!(!line.contains("confirm_trigger"), "{line}");

    // A title below the ask threshold: refused as `llm_none`, band `refuse`.
    // No fixture row has a title below 0.4, so the mid-band reply's p is
    // changed in code.
    let row = fixture(MID_BAND);
    let mut reply = row["response"].clone();
    reply["answers"]["r"]["probabilities"]["More or Less: Behind the Stats"] = json!(0.35);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(reply),
    )
    .await;
    assert_refused(&turn);
    let line = rank_line(&turn.logs, "refused as unknown_entity");
    assert!(
        line.contains(r#"rank_path="llm_none" below_min_plausible=false ranker="kev" ranker_choice=More or Less: Behind the Stats ranker_p=0.35 ranker_band="refuse""#),
        "{line}"
    );
    assert!(!line.contains("confirm_trigger"), "{line}");
}

/// Kev unreachable or malformed: the rank event names the ranker and carries
/// the failure reason, and none of the three answer attributes.
#[tokio::test]
async fn kev_failures_carry_no_answer_attributes() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let mut malformed = row["response"].clone();
    malformed["answers"]["r"]["choice"] = json!("A Title Nobody Offered");

    for (scores, reply, rank_path) in [
        (PLAUSIBLE, KevReply::Unreachable, "fallback_no_opinion"),
        (
            IMPLAUSIBLE,
            KevReply::Unreachable,
            "fallback_low_confidence",
        ),
        (PLAUSIBLE, KevReply::Body(malformed), "llm_invalid"),
    ] {
        let turn = kev_turn(Surface::Mcp, resolver_body(&row, &scores), reply).await;
        let line = rank_line(&turn.logs, rank_path);
        assert!(line.contains(r#"ranker="kev""#), "{line}");
        for absent in ["ranker_choice", "ranker_p", "ranker_band"] {
            assert!(!line.contains(absent), "{absent} on a failure: {line}");
        }
        if rank_path != "llm_invalid" {
            assert!(
                line.contains("ollama_err=Some("),
                "failure reason missing: {line}"
            );
        }
        assert_closed_value_sets(&turn.logs);
    }
}

/// The Gemma backend's rank events are today's, byte for byte: no `ranker`
/// attribute and no answer attributes (the Loki contract is pinned in full by
/// `level4_http_e2e.rs::on_demand_rank_path_log_contract_is_unchanged`).
#[tokio::test]
async fn the_gemma_backend_rank_events_carry_no_ranker_attributes() {
    let _guard = lock_env();
    let row = fixture(PLAY_BAND);
    let turn = turn_with(Surface::Mcp, resolver_body(&row, &PLAUSIBLE), None).await;
    assert_eq!(turn.gemma_calls, 1, "the default backend is Gemma");
    assert_eq!(turn.kev_calls, 0);
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(&format!(
            r#"on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id={} chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger="none" llm_reason=None ollama_err=None query=the news"#,
            pid(0)
        )),
        "{line}"
    );
    assert!(!line.contains("ranker"), "{line}");
}

// ── 5.7: an answer to the question skips the ranker ───────────────────────────

/// The follow-up decider's prompt, which marks its request among the chats.
const DECIDER_PROMPT_MARKER: &str = "answer:<id>";

/// Answer a `PickFrom` window offering `offered` (id, label) with `answer_id`,
/// on a Kev backend serving `kev`. The re-entry's scoped extraction echoes the
/// answered label back as `play_audio(name)`, as Gemma does.
async fn answer_turn(
    offered: &[(&str, &str)],
    answer_id: &'static str,
    re_search: Value,
    kev: KevReply,
) -> Turn {
    let resolver = spawn_resolver(re_search).await;
    let (ollama, gemma_calls) = spawn_ollama(move |body: &Value| {
        if body.to_string().contains(DECIDER_PROMPT_MARKER) {
            return json!({
                "message": {"role": "assistant", "content": format!("answer:{answer_id}")},
                "done": true
            });
        }
        let utterance = body["messages"]
            .as_array()
            .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string();
        json!({
            "message": {
                "role": "assistant",
                "tool_calls": [{"function": {
                    "name": "play_audio",
                    "arguments": {"name": utterance, "heard_text": utterance}
                }}]
            },
            "done": true
        })
    })
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let (kev_url, kev_calls, _kev_server) = spawn_kev(kev).await;

    let mut cfg = base_config(&resolver, &ollama, "behind the stats").await;
    cfg.subsystems.ranker = kev_config(&kev_url);
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .open_follow_up(
            Clarification {
                skill: "bbc".to_string(),
                kind: ClarificationKind::PickFrom,
                candidates: offered
                    .iter()
                    .map(|(id, label)| Candidate {
                        id: id.to_string(),
                        label: label.to_string(),
                    })
                    .collect(),
                original_query: "more or less".to_string(),
                prompt_spoken: "I'm not sure. Did you mean …?".to_string(),
                rounds_used: 0,
                on_dismiss: None,
            },
            std::time::Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let orchestrator = spawn_server(router(state.clone())).await;
    let (status, body) =
        multipart_listen_with_source(&orchestrator.base_url, b"RIFFfakeWAVE", "follow_up").await;
    Turn {
        status,
        body,
        state,
        played: played(&resolver).await,
        kev_calls: kev_calls.load(Ordering::SeqCst),
        gemma_calls: gemma_calls.load(Ordering::SeqCst),
        logs: String::new(),
    }
}

/// The user answered "More or Less: Behind the Stats". The re-search by that
/// label is not a deterministic clear (several close scores), and Kev would be
/// unsure of it (the mid-band reply), which on a follow-up turn would refuse.
/// The answered candidate is in the re-fetched shortlist by `programme_id`, so
/// it plays and Kev is never asked (design "Decided 2026-11-24" item 2).
#[tokio::test]
async fn an_answer_in_the_re_fetched_shortlist_plays_without_asking_kev() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = answer_turn(
        &[
            (&pid(1), "More or Less: Behind the Stats"),
            (&pid(0), "More Than a Game"),
        ],
        "kev00001",
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_eq!(
        turn.kev_calls, 0,
        "the user already chose; Kev must not be asked"
    );
    assert_no_gemma(&turn);
    assert_eq!(turn.played, vec![pid(1)], "{}", turn.body);
    assert_eq!(turn.status, StatusCode::OK);
    assert!(!turn.state.conversation.is_awaiting_follow_up().await);
}

/// Decided for task 5.7: when the answered id is NOT in the re-fetched
/// shortlist, the turn ranks as an ordinary follow-up turn. Here Kev is unsure,
/// and a follow-up turn cannot open a second window, so it refuses.
#[tokio::test]
async fn an_answer_missing_from_the_re_fetched_shortlist_is_ranked_and_cannot_ask() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = answer_turn(
        &[
            ("kev09999", "More or Less: Behind the Stats"),
            (&pid(0), "More Than a Game"),
        ],
        "kev09999",
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_eq!(
        turn.kev_calls, 1,
        "an id the resolver no longer returns is ranked"
    );
    assert_no_gemma(&turn);
    assert_refused(&turn);
    assert!(
        turn.state.conversation.live_follow_up().await.is_none(),
        "a follow-up turn never opens a second window"
    );
}
