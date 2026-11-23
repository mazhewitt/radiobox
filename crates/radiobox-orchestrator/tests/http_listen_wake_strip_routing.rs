//! `/listen` wake-phrase strip routing for `source=wakeword`: what the
//! skills router (or the LLM) receives after the regex pass, the j-word
//! wildcard, repeated wake phrases and the fuzzy wake-prefix table, driven
//! through the real handler with an ASR stub, a capturing Ollama stub, a
//! canned-cue satellite stub and the handler's per-turn diagnostic log line.
//!
//! The log is captured by ONE process-global subscriber for this binary
//! (see `http_listen_wake_strip.rs`). Every test uses distinct transcripts
//! and only reads the lines that carry them.

mod http_common;

use axum::body::to_bytes;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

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

/// The binary-wide log capture, installed on first use.
fn logs() -> &'static Capture {
    static LOGS: OnceLock<Capture> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .finish();
        tracing::subscriber::set_global_default(subscriber)
            .expect("the only subscriber in this binary");
        logs
    })
}

/// Captured log lines that contain `needle`.
fn log_lines_with(needle: &str) -> Vec<String> {
    let bytes = logs().0.lock().unwrap_or_else(|e| e.into_inner()).clone();
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|l| l.contains(needle))
        .map(str::to_string)
        .collect()
}

/// The handler's `[listen] post-ASR transcript ready` diagnostic for the
/// turn whose raw transcript is `raw`.
fn transcript_ready_line(raw: &str) -> String {
    let needle = format!("raw_transcript={raw} stripped_transcript=");
    let lines: Vec<String> = log_lines_with(&needle)
        .into_iter()
        .filter(|l| l.contains("[listen] post-ASR transcript ready"))
        .collect();
    assert_eq!(lines.len(), 1, "expected one diagnostic for {raw:?}: {lines:?}");
    lines[0].clone()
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

/// The wake-phrase strip regex the orchestrator ships with (the
/// `RADIOBOX_WAKE_PHRASE_STRIP_REGEX` default), not `test_config()`'s older
/// literal pattern. Caller holds `env_guard()`.
fn production_strip_regex() -> String {
    std::env::remove_var("RADIOBOX_WAKE_PHRASE_STRIP_REGEX");
    let previous_asr = std::env::var("RADIOBOX_ASR_URL").ok();
    std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:1");
    let regex = radiobox_orchestrator::config::Config::from_env()
        .expect("config from env")
        .wake_phrase_strip_regex;
    match previous_asr {
        Some(prev) => std::env::set_var("RADIOBOX_ASR_URL", prev),
        None => std::env::remove_var("RADIOBOX_ASR_URL"),
    }
    regex
}

/// Ollama stub that records every `/api/chat` body and answers with prose
/// (no tool call), so a turn that reaches the LLM ends as a no-route.
async fn spawn_capturing_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let tracked = seen.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                tracked.lock().unwrap().push(body);
                Json(json!({
                    "message": { "role": "assistant", "content": "" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    ))
    .await;
    (server, seen)
}

struct Turn {
    body: Value,
    llm: Vec<Value>,
    canned: Vec<String>,
}

/// Runs one `source=wakeword` `/listen` turn whose ASR transcript is
/// `transcript`, with a satellite stub recording `/play-canned/<id>`.
/// `dry_run=false` lets the satellite client really POST canned cues.
async fn wakeword_turn(transcript: &'static str, dry_run: bool) -> Turn {
    logs();
    let _guard = env_guard();
    let (ollama, llm_bodies) = spawn_capturing_ollama().await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let (satellite, satellite_calls) = spawn_canned_satellite().await;

    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.satellite_url = satellite.base_url.clone();
    cfg.dry_run = dry_run;
    cfg.wake_phrase_strip_regex = production_strip_regex();
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-wake-strip-routing",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body bytes");
    let body: Value = serde_json::from_slice(&bytes).expect("listen JSON");

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    let llm = llm_bodies.lock().unwrap().clone();
    let canned = satellite_calls.lock().unwrap().play_canned.clone();
    Turn { body, llm, canned }
}

/// The user-message contents of every recorded LLM request.
fn llm_user_texts(bodies: &[Value]) -> Vec<String> {
    bodies
        .iter()
        .flat_map(|b| b["messages"].as_array().cloned().unwrap_or_default())
        .filter(|m| m["role"] == json!("user"))
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Asserts the regex pass stripped `raw` to `stripped` (no fuzzy match).
fn assert_regex_stripped(raw: &str, stripped: &str) {
    let line = transcript_ready_line(raw);
    assert!(
        line.contains(&format!(
            "stripped_transcript={stripped} stripped=true stripped_fuzzy=false fuzzy_removed=-"
        )),
        "{raw:?} must be regex-stripped to {stripped:?}: {line}"
    );
}

/// Asserts the turn was claimed by `playback_control` with no LLM call.
fn assert_playback_claim(turn: &Turn) {
    assert!(turn.llm.is_empty(), "no LLM call expected: {:?}", turn.llm);
    assert_eq!(turn.body["tool"], json!("playback_control"), "body: {}", turn.body);
}

/// Asserts `playback_control` claimed the turn as a stop, with no LLM call.
fn assert_stop_claim(turn: &Turn) {
    assert_playback_claim(turn);
    assert_eq!(turn.body["result"]["action"], json!("stop"), "body: {}", turn.body);
}

/// "hey jarvis play radio 4" from a wakeword: the regex pass (not the fuzzy
/// table) strips "hey jarvis", the live-radio skill claims "play radio 4"
/// with no LLM call, no late boop is POSTed, and the per-turn diagnostic
/// carries raw/stripped transcripts and `stripped_fuzzy=false`. A stripped
/// remainder no skill claims reaches the LLM as the stripped text.
// spec: speech-understanding/default-strip-removes-the-wake-phrase-from-a-one-shot-command
// spec: speech-understanding/non-empty-post-strip-transcript-proceeds-normally
#[tokio::test]
async fn wakeword_hey_jarvis_play_radio_4_is_regex_stripped_and_claimed_by_live_radio() {
    let turn = wakeword_turn("hey jarvis play radio 4", false).await;

    let line = transcript_ready_line("hey jarvis play radio 4");
    assert!(
        line.contains("raw_transcript=hey jarvis play radio 4 stripped_transcript=play radio 4 stripped=true stripped_fuzzy=false"),
        "diagnostic: {line}"
    );
    assert!(turn.llm.is_empty(), "no LLM call expected: {:?}", turn.llm);
    assert_eq!(turn.body["tool"], json!("play_live_radio"), "body: {}", turn.body);
    assert!(
        !turn.canned.iter().any(|id| id == "boop"),
        "a non-empty post-strip transcript must not boop: {:?}",
        turn.canned
    );

    let unclaimed = wakeword_turn("hey jarvis tell me about badgers", true).await;
    assert_regex_stripped("hey jarvis tell me about badgers", "tell me about badgers");
    assert_eq!(llm_user_texts(&unclaimed.llm), ["tell me about badgers"]);
}

/// "hey, java stop." (Whisper's "java" for "jarvis") strips via the j-word
/// wildcard to "stop.", which `playback_control` claims with no LLM call;
/// "javid", "jevis" and "jarbis" strip the same way, and an unclaimed
/// remainder reaches the LLM as the stripped text.
// spec: speech-understanding/j-word-wildcard-covers-whisper-mis-hearings-of-jarvis
#[tokio::test]
async fn wakeword_j_word_mis_hearings_of_jarvis_are_stripped_before_routing() {
    let turn = wakeword_turn("hey, java stop.", true).await;
    assert_regex_stripped("hey, java stop.", "stop.");
    assert_stop_claim(&turn);

    for raw in ["hey javid stop.", "hey jevis stop.", "hey jarbis stop."] {
        let turn = wakeword_turn(raw, true).await;
        assert_regex_stripped(raw, "stop.");
        assert_stop_claim(&turn);
    }

    let unclaimed = wakeword_turn("hey, java tell me about otters.", true).await;
    assert_regex_stripped("hey, java tell me about otters.", "tell me about otters.");
    assert_eq!(llm_user_texts(&unclaimed.llm), ["tell me about otters."]);
}

/// "hey jarvis hey jarvis stop" strips up to the last wake phrase; the
/// router receives "stop", claimed by `playback_control` with no LLM call.
// spec: speech-understanding/repeated-wake-phrases-collapse-to-whatever-follows-the-last-one
#[tokio::test]
async fn wakeword_repeated_wake_phrases_collapse_to_the_command_after_the_last() {
    let turn = wakeword_turn("hey jarvis hey jarvis stop", true).await;
    assert_regex_stripped("hey jarvis hey jarvis stop", "stop");
    assert_stop_claim(&turn);
}

/// "my job is resume." strips via the fuzzy table's "my job is" entry to
/// "resume." (not the regex's "is resume."), claimed by `playback_control`
/// with no LLM call; the diagnostic marks the fuzzy strip.
// spec: speech-understanding/fuzzy-table-pass-catches-non-j-word-wake-phrase-renderings
#[tokio::test]
async fn wakeword_my_job_is_fuzzy_strip_routes_resume_with_fuzzy_diagnostic() {
    let turn = wakeword_turn("my job is resume.", true).await;
    let line = transcript_ready_line("my job is resume.");
    assert!(
        line.contains("stripped_transcript=resume. stripped=true stripped_fuzzy=true fuzzy_removed=my job is"),
        "diagnostic: {line}"
    );
    assert_playback_claim(&turn);
}

/// medium.en's "your job is" / "the day job is" renderings strip via the
/// fuzzy table: "increase volume." reaches the LLM as that text, and
/// "resume playing." is claimed by `playback_control` with no LLM call.
// spec: speech-understanding/fuzzy-table-pass-covers-medium-en-s-residual-wake-prefix-renderings
#[tokio::test]
async fn wakeword_medium_en_fuzzy_prefixes_route_the_clean_command() {
    let volume = wakeword_turn("your job is increase volume.", true).await;
    let line = transcript_ready_line("your job is increase volume.");
    assert!(
        line.contains("stripped_transcript=increase volume. stripped=true stripped_fuzzy=true fuzzy_removed=your job is"),
        "diagnostic: {line}"
    );
    assert_eq!(llm_user_texts(&volume.llm), ["increase volume."]);

    let resume = wakeword_turn("the day job is resume playing.", true).await;
    let line = transcript_ready_line("the day job is resume playing.");
    assert!(
        line.contains("stripped_transcript=resume playing. stripped=true stripped_fuzzy=true fuzzy_removed=the day job is"),
        "diagnostic: {line}"
    );
    assert_playback_claim(&resume);
}

/// "play radio 4" from a wakeword (the wake phrase clipped from the WAV):
/// neither the fuzzy table nor the regex matches, a `wake.strip_miss`
/// diagnostic is logged at DEBUG, the router receives the unmodified
/// transcript, and the turn resolves exactly as the stripped
/// "hey jarvis play radio 4" turn does.
// spec: speech-understanding/strip-miss-falls-through-unstripped-with-diagnostic
#[tokio::test]
async fn wakeword_strip_miss_routes_the_unstripped_transcript_like_a_strip() {
    let miss = wakeword_turn("play radio 4", true).await;

    let line = transcript_ready_line("play radio 4");
    assert!(
        line.contains("stripped_transcript=play radio 4 stripped=false stripped_fuzzy=false fuzzy_removed=-"),
        "neither fuzzy nor regex may match: {line}"
    );
    let misses: Vec<String> = log_lines_with("wake.strip_miss")
        .into_iter()
        .filter(|l| l.contains("transcript_preview=play radio 4"))
        .collect();
    assert_eq!(misses.len(), 1, "one strip-miss diagnostic: {misses:?}");
    assert!(misses[0].contains("DEBUG"), "strip miss logged at DEBUG: {}", misses[0]);

    let hit = wakeword_turn("hey, jarvis play radio 4", true).await;
    assert!(miss.llm.is_empty(), "no LLM call expected: {:?}", miss.llm);
    assert_eq!(miss.body["tool"], json!("play_live_radio"), "body: {}", miss.body);
    assert_eq!(miss.body["tool"], hit.body["tool"]);
    assert_eq!(miss.body["result"], hit.body["result"], "miss: {} hit: {}", miss.body, hit.body);
}
