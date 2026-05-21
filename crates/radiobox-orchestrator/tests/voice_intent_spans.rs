//! Verifies that the `voice.intent` span emitted by the orchestrator
//! carries the new `attrs.scope` field (`"scoped"` or `"aggregator"`)
//! and, on the scoped path, `attrs.skill` set to the owning skill id.
//!
//! Per the `tighten-voice-turn-latency-budget` spec delta on
//! `latency-observability` — scenarios "Voice-intent span emitted on
//! scoped-skill LLM call" and "Voice-intent span emitted on aggregator
//! LLM call".

mod http_common;

use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tracing::subscriber::with_default;
use tracing_subscriber::layer::SubscriberExt;

struct SpanCapture(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for SpanCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().target() == "radiobox.span" {
            let mut visitor = MsgVisitor(String::new());
            event.record(&mut visitor);
            self.0.lock().unwrap().push(visitor.0);
        }
    }
}

struct MsgVisitor(String);
impl tracing::field::Visit for MsgVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_string();
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

fn capture() -> (
    impl tracing::Subscriber + Send + Sync,
    Arc<Mutex<Vec<String>>>,
) {
    let buf = Arc::new(Mutex::new(Vec::<String>::new()));
    let layer = SpanCapture(buf.clone());
    let sub = tracing_subscriber::registry().with(layer);
    (sub, buf)
}

fn voice_intent_spans(buf: &Arc<Mutex<Vec<String>>>) -> Vec<Value> {
    buf.lock()
        .unwrap()
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["stage"] == "voice.intent")
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn aggregator_path_voice_intent_span_carries_scope_aggregator() {
    let _guard = env_guard();

    // Aggregator returns a now_playing tool call. Phrasing
    // "tell me what's currently playing" doesn't fast-path through any
    // scoped skill (NowPlaying regex is more specific than that), so it
    // falls through to the aggregator.
    let ollama = spawn_ollama_returning_tool(
        "now_playing",
        json!({"heard_text": "tell me what's currently playing"}),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state);

    let (sub, buf) = capture();
    with_default(sub, || {
        let app2 = app.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let (_status, _json) =
                    post_say_text(app2, "tell me what's currently playing").await;
            });
        });
    });

    std::env::remove_var("OLLAMA_BASE_URL");

    let spans = voice_intent_spans(&buf);
    assert_eq!(
        spans.len(),
        1,
        "expected one voice.intent span (aggregator path), got {}: lines={:?}",
        spans.len(),
        buf.lock().unwrap()
    );
    let span = &spans[0];
    assert_eq!(
        span["attrs"]["scope"],
        json!("aggregator"),
        "aggregator path must carry attrs.scope=aggregator; span: {span}"
    );
    assert!(
        span["attrs"]["model"].is_string(),
        "voice.intent must carry attrs.model; span: {span}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn scoped_path_voice_intent_span_carries_scope_and_skill() {
    let _guard = env_guard();

    // Force the BBC scoped LLM path: "play that bbc thing about climate"
    // hits BBC's keyword-claim (which `bbc` matches) and dispatches
    // through BBC's scoped LLM with the BBC scoped prompt + tools. The
    // mock returns a play_audio tool call.
    let ollama = spawn_ollama_returning_tool(
        "play_audio",
        json!({"query": "climate", "heard_text": "play that bbc thing about climate"}),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state);

    let (sub, buf) = capture();
    with_default(sub, || {
        let app2 = app.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let (_status, _json) =
                    post_say_text(app2, "play that bbc thing about climate").await;
            });
        });
    });

    std::env::remove_var("OLLAMA_BASE_URL");

    let spans = voice_intent_spans(&buf);
    assert_eq!(
        spans.len(),
        1,
        "expected one voice.intent span (scoped path), got {}: lines={:?}",
        spans.len(),
        buf.lock().unwrap()
    );
    let span = &spans[0];
    assert_eq!(
        span["attrs"]["scope"],
        json!("scoped"),
        "scoped path must carry attrs.scope=scoped; span: {span}"
    );
    assert_eq!(
        span["attrs"]["skill"],
        json!("bbc"),
        "scoped path must name the owning skill; span: {span}"
    );
    assert!(
        span["attrs"]["model"].is_string(),
        "voice.intent must carry attrs.model; span: {span}"
    );
}
