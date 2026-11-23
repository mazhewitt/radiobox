//! `/listen` wake-phrase strip wiring for `source=wakeword`: the fuzzy
//! wake-prefix table and the low-confidence silent no-route path, driven
//! through the real handler with an ASR stub, a capturing Ollama stub and
//! the handler's own per-turn diagnostic log line.
//!
//! The log is captured by ONE process-global subscriber for this binary
//! (thread-scoped subscribers lose lines to tracing's process-wide callsite
//! cache, see `a10_gate_nudge_turn_id.rs`). Every test uses a distinct
//! transcript and only reads the lines that carry it.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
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

/// Runs one `source=wakeword` `/listen` turn whose ASR transcript is
/// `transcript`; returns the response body and the recorded LLM bodies.
async fn wakeword_turn(transcript: &'static str) -> (Value, Vec<Value>) {
    source_turn(transcript, "wakeword").await
}

/// Runs one `/listen` turn from `source` whose ASR transcript is
/// `transcript`; returns the response body and the recorded LLM bodies.
async fn source_turn(transcript: &'static str, source: &str) -> (Value, Vec<Value>) {
    logs();
    let _guard = env_guard();
    let (ollama, llm_bodies) = spawn_capturing_ollama().await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.wake_phrase_strip_regex = production_strip_regex();
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-wake-strip",
            "RIFFfakeWAVE",
            Some(source),
            None,
            None,
            None,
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
    let bodies = llm_bodies.lock().unwrap().clone();
    (body, bodies)
}

/// "my job is." is the fuzzy wake prefix and nothing else: the handler takes
/// the empty post-strip short-circuit (no LLM call, `stripped_empty` result)
/// and its short-circuit diagnostic carries `stripped_fuzzy=true`.
// spec: speech-understanding/fuzzy-only-transcript-short-circuits-the-same-as-a-regex-only-match
#[tokio::test]
async fn fuzzy_only_wake_prefix_short_circuits_with_stripped_fuzzy_diagnostic() {
    let (body, llm) = wakeword_turn("my job is.").await;

    assert_eq!(body["result"]["stripped_empty"], json!(true), "body: {body}");
    assert!(llm.is_empty(), "the LLM must not be invoked: {llm:?}");
    let lines: Vec<String> = log_lines_with("raw_transcript=my job is. stripped_fuzzy=")
        .into_iter()
        .filter(|l| l.contains("wake.stripped_empty:"))
        .collect();
    assert_eq!(lines.len(), 1, "short-circuit diagnostic: {lines:?}");
    assert!(
        lines[0].ends_with("raw_transcript=my job is. stripped_fuzzy=true fuzzy_removed=my job is"),
        "short-circuit diagnostic must mark the fuzzy strip: {}",
        lines[0]
    );
}

/// "play the my job is done podcast" only contains a table entry mid-way:
/// no fuzzy entry matches, so the fuzzy pass strips nothing and the turn
/// falls through to the regex pass (which, on its own, does strip
/// "the my job " here via its "my" + j-word branch: the spec only promises
/// the fuzzy pass stays out of it).
// spec: speech-understanding/fuzzy-table-entry-does-not-eat-content-initial-utterances-that-merely-resemble-it
#[tokio::test]
async fn fuzzy_table_does_not_strip_a_content_initial_lookalike() {
    let raw = "play the my job is done podcast";
    let _ = wakeword_turn(raw).await;

    let line = transcript_ready_line(raw);
    assert!(
        line.ends_with("stripped_fuzzy=false fuzzy_removed=-"),
        "the fuzzy table must not match a mid-utterance entry: {line}"
    );
}

/// A wakeword turn at confidence 0.55 (below the 0.80 gate) whose aggregator
/// picks no tool speaks nothing AND releases the listen-window duck: the
/// ducked BBC programme is unpaused at end-of-listen.
// spec: speech-understanding/low-confidence-wakeword-miss-stays-silent
#[tokio::test]
async fn low_confidence_no_route_stays_silent_and_releases_the_duck() {
    logs();
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (piper, piper_calls) = spawn_piper_capturing_text().await;
    let (resolver, requests) = spawn_unpause_tracking_resolver().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.no_route_wake_confidence = 0.80;

    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
        .await;
    let _token = state.conversation.start(&state).await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-noroute-lo-duck",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.55"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("listen body"),
    )
    .expect("listen JSON");
    assert_eq!(body["result"]["state"], json!("no_speech"), "body: {body}");
    assert!(
        piper_calls.lock().unwrap().is_empty(),
        "a low-confidence no-route wake must speak nothing"
    );
    assert_eq!(
        requests.lock().unwrap().as_slice(),
        ["unpause"],
        "the listen-window duck must be released"
    );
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

/// "play jarvis cocker" (a real artist request) is neither a fuzzy table
/// entry nor a regex match: no strip of either kind, and the LLM gets the
/// transcript unmodified. "play jarvis cocker on spotify" and the medium.en
/// rendering "play jarvis resume." (the accepted gap) stay unstripped too;
/// the spotify variant is claimed by the Spotify skill, so no LLM call.
// spec: speech-understanding/no-table-entry-strips-a-legitimate-play-jarvis-name-command
#[tokio::test]
async fn play_jarvis_name_command_is_not_stripped_and_reaches_the_llm_unmodified() {
    let raw = "play jarvis cocker";
    let (_, llm) = wakeword_turn(raw).await;
    assert_eq!(llm_user_texts(&llm), [raw], "the LLM must see it unmodified");

    wakeword_turn("play jarvis cocker on spotify").await;
    wakeword_turn("play jarvis resume.").await;
    for raw in ["play jarvis cocker", "play jarvis cocker on spotify", "play jarvis resume."] {
        let line = transcript_ready_line(raw);
        assert!(
            line.contains(&format!(
                "stripped_transcript={raw} stripped=false stripped_fuzzy=false fuzzy_removed=-"
            )),
            "neither the fuzzy table nor the regex may strip: {line}"
        );
    }
}

/// "ay jarvis what's the time" (the "hey" mis-transcribed) strips to
/// "what's the time", which is what the LLM sees.
// spec: speech-understanding/strip-handles-common-mis-transcriptions
#[tokio::test]
async fn ay_jarvis_mis_transcription_is_stripped_before_the_llm() {
    let raw = "ay jarvis what's the time";
    let (_, llm) = wakeword_turn(raw).await;

    let line = transcript_ready_line(raw);
    assert!(
        line.contains("stripped_transcript=what's the time stripped=true stripped_fuzzy=false"),
        "the regex pass must strip \"ay jarvis\": {line}"
    );
    assert_eq!(llm_user_texts(&llm), ["what's the time"]);
}

/// `source=cli` with "hey jarvis play radio 4" in the WAV: no strip of any
/// kind, and the LLM sees the transcript unmodified.
// spec: speech-understanding/strip-does-not-apply-to-non-wakeword-sources
#[tokio::test]
async fn cli_source_transcript_is_not_stripped_and_reaches_the_llm_unmodified() {
    let raw = "hey jarvis play radio 4";
    let (body, llm) = source_turn(raw, "cli").await;

    let lines: Vec<String> = log_lines_with(&format!("raw_transcript={raw} stripped_transcript="))
        .into_iter()
        .filter(|l| l.contains("source=cli"))
        .collect();
    assert_eq!(lines.len(), 1, "one cli diagnostic: {lines:?}");
    assert!(
        lines[0].contains("stripped_transcript=hey jarvis play radio 4 stripped=false stripped_fuzzy=false fuzzy_removed=-"),
        "a cli transcript must not be stripped: {}",
        lines[0]
    );
    assert_eq!(llm_user_texts(&llm), [raw], "the LLM must see it unmodified");
    assert_ne!(body["tool"], json!("play_live_radio"), "body: {body}");
}
