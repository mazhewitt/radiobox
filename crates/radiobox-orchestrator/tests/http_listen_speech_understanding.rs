//! `speech-understanding` wake-phrase strip scenarios, proven end to end
//! through the real `/listen` handler: an in-process tonic ASR stub supplies
//! the transcript, an Ollama stub records every `/api/chat` body (so "the LLM
//! sees X" and "the LLM is not invoked" are observed, not assumed), a
//! satellite stub records the late-boop, and a thread-local tracing
//! subscriber captures the handler's INFO diagnostics.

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
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// The production default `RADIOBOX_WAKE_PHRASE_STRIP_REGEX` (verbatim from
/// `Config::from_env`); `Config::test_default` carries an older
/// start-anchored pattern, so the strip scenarios pin the real one.
const PROD_WAKE_STRIP_REGEX: &str = r"(\b(hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+|^\s*-?\s*j\w+[,.!?\s\-]+|^\s*-?\s*now\s+this\s+is[,.!?\s\-]+";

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

/// Ollama stub that records every `/api/chat` body and answers with empty
/// prose (no tool call), so a fall-through turn ends as a no-route.
async fn spawn_recording_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let server = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(body);
                Json(json!({
                    "message": { "role": "assistant", "content": "" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    ))
    .await;
    (server, bodies)
}

/// The non-system message contents of every recorded `/api/chat` body.
fn llm_utterances(bodies: &[Value]) -> Vec<Value> {
    bodies
        .iter()
        .flat_map(|b| {
            b["messages"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| m["role"] != "system")
                .map(|m| m["content"].clone())
        })
        .collect()
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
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
    fn lines(&self) -> Vec<String> {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .lines()
            .map(str::to_string)
            .collect()
    }
}

struct Turn {
    body: Value,
    llm_bodies: Vec<Value>,
    boops: Vec<String>,
    logs: Vec<String>,
}

/// Drive one `/listen` turn with `transcript` from the ASR stub. The tracing
/// subscriber is thread-local (`set_default`) and `#[tokio::test]` runs on
/// a current-thread runtime, so the handler's logs land in this capture only.
/// `dry_run=false` lets the satellite client really POST the late boop; keep
/// it `true` for turns a skill would dispatch to the (absent) resolver.
async fn run_turn(transcript: &'static str, source: &str, dry_run: bool) -> Turn {
    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    let _sub = tracing::subscriber::set_default(subscriber);

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, llm_bodies) = spawn_recording_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let (satellite, satellite_calls) = spawn_canned_satellite().await;

    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.satellite_url = satellite.base_url.clone();
    cfg.wake_phrase_strip_regex = PROD_WAKE_STRIP_REGEX.to_string();
    cfg.dry_run = dry_run;
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-speech-understanding",
            "RIFFfakeWAVE",
            Some(source),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body");
    let body: Value = serde_json::from_slice(&bytes).expect("listen JSON");

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    let llm_bodies = llm_bodies.lock().unwrap().clone();
    let boops = satellite_calls.lock().unwrap().play_canned.clone();
    Turn {
        body,
        llm_bodies,
        boops,
        logs: logs.lines(),
    }
}

fn log_line<'a>(logs: &'a [String], needle: &str) -> &'a str {
    logs.iter()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no log line containing {needle:?}: {logs:#?}"))
}

/// Asserts the empty-post-strip short-circuit: no LLM call, the late boop
/// was POSTed to the satellite, and the listen window was held open for the
/// re-prompt.
fn assert_empty_post_strip_short_circuit(turn: &Turn) {
    assert!(
        turn.llm_bodies.is_empty(),
        "LLM must not be invoked: {:?}",
        turn.llm_bodies
    );
    assert_eq!(turn.boops, vec!["boop".to_string()], "late-boop cue");
    log_line(&turn.logs, "wake.stripped_empty:");
    log_line(&turn.logs, "wake.reprompt:");
}

// spec: speech-understanding/a-short-trailing-j-word-utterance-is-the-wake-phrase-whatever-the-asr-made-of-the-hey
#[tokio::test]
async fn wakeword_short_trailing_j_word_utterance_short_circuits_without_llm() {
    let _guard = env_guard();
    let turn = run_turn("happy jarvis.", "wakeword", false).await;

    let line = log_line(&turn.logs, "wake.strip_wake_only_utterance");
    assert!(line.contains(" INFO "), "{line}");
    assert_empty_post_strip_short_circuit(&turn);
}

/// Asserts the wake-only pass did not fire and the LLM saw `transcript`
/// verbatim, with no late boop.
fn assert_reaches_llm_intact(turn: &Turn, transcript: &str) {
    assert!(
        !turn
            .logs
            .iter()
            .any(|l| l.contains("wake.strip_wake_only_utterance")),
        "wake-only pass must not fire on {transcript:?}: {:#?}",
        turn.logs
    );
    assert!(turn.boops.is_empty(), "no late boop: {:?}", turn.boops);
    let utterances = llm_utterances(&turn.llm_bodies);
    assert!(!utterances.is_empty(), "LLM was never invoked: {}", turn.body);
    for u in utterances {
        assert_eq!(u, Value::String(transcript.to_string()));
    }
}

// spec: speech-understanding/a-j-word-with-content-after-it-is-a-request-not-a-wake-phrase
#[tokio::test]
async fn wakeword_j_word_with_content_after_it_reaches_the_llm_intact() {
    let _guard = env_guard();
    // The scenario's own transcript: the j-word is not the last word, so
    // the end-of-utterance guard (last token must be the j-word) rejects it.
    let turn = run_turn("play jarvis cocker", "wakeword", true).await;
    assert_reaches_llm_intact(&turn, "play jarvis cocker");

    // Content after the j-word that the word tokenizer does not see (a
    // digit): only the "nothing but punctuation after the j-word" half of
    // the guard keeps this a request.
    let turn = run_turn("play jarvis 4", "wakeword", true).await;
    assert_reaches_llm_intact(&turn, "play jarvis 4");
}

// spec: speech-understanding/find-last-match-eats-whisper-hallucinations-before-the-wake-phrase
#[tokio::test]
async fn wakeword_find_last_match_eats_hallucinated_prefix_and_short_circuits() {
    let _guard = env_guard();
    let turn = run_turn("- nothing. - hey, jarvis.", "wakeword", false).await;

    // The regex pass (not the fuzzy table, not the wake-only shape) found the
    // last wake phrase and left nothing after it.
    assert!(
        !turn
            .logs
            .iter()
            .any(|l| l.contains("wake.strip_wake_only_utterance")),
        "{:#?}",
        turn.logs
    );
    let line = log_line(&turn.logs, "wake.stripped_empty:");
    assert!(line.contains("stripped_fuzzy=false"), "{line}");
    assert_empty_post_strip_short_circuit(&turn);

    // The scenario's transcript has a single wake-phrase match, so first and
    // last coincide. When the hallucinated prefix itself contains a wake
    // phrase, only taking the LAST match leaves an empty remainder (the
    // first would leave "nothing. - hey, jarvis." for the LLM).
    let turn = run_turn("- hey jarvis. nothing. - hey, jarvis.", "wakeword", false).await;
    let line = log_line(&turn.logs, "wake.stripped_empty:");
    assert!(line.contains("stripped_fuzzy=false"), "{line}");
    assert_empty_post_strip_short_circuit(&turn);
}

// spec: speech-understanding/follow-up-transcripts-never-use-the-fuzzy-table
#[tokio::test]
async fn follow_up_transcript_skips_fuzzy_table_and_reaches_llm_unmodified() {
    let _guard = env_guard();
    let turn = run_turn("great jarvis, increased volume.", "follow_up", true).await;

    let diag = log_line(&turn.logs, "[listen] post-ASR transcript ready");
    assert!(diag.contains("stripped=false"), "{diag}");
    assert!(diag.contains("stripped_fuzzy=false"), "{diag}");
    let utterances = llm_utterances(&turn.llm_bodies);
    assert!(!utterances.is_empty(), "LLM was never invoked: {}", turn.body);
    for u in utterances {
        assert_eq!(
            u,
            Value::String("great jarvis, increased volume.".to_string())
        );
    }
}

/// Confident wakeword miss: real words past the wake phrase, no skill claims
/// them, the aggregator returns no tool call → the teaching backstop is
/// spoken via Piper AND the ducked listen window is released (BBC unpaused).
// spec: speech-understanding/confident-wakeword-miss-speaks-an-apology
#[tokio::test]
async fn confident_wakeword_miss_speaks_teaching_line_and_releases_the_duck() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let (ollama, llm_bodies) = spawn_recording_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let (resolver, resolver_requests) = spawn_unpause_tracking_resolver().await;

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.no_route_wake_confidence = 0.80;
    cfg.asr_url = spawn_asr_stub("hey jarvis tell me about otters").await;

    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
        .await;
    let _token = state.conversation.start(&state).await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-confident-miss",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    assert!(
        !llm_bodies.lock().unwrap().is_empty(),
        "aggregator must have been asked"
    );
    assert_eq!(
        piper_texts.lock().unwrap().as_slice(),
        [radiobox_common::help_topics::no_route_teaching()],
        "teaching backstop spoken exactly once via Piper"
    );
    assert_eq!(
        resolver_requests.lock().unwrap().as_slice(),
        ["unpause"],
        "listen window duck must be released"
    );

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}
