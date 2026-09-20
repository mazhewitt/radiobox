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
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

/// Span lines are now bare JSON written to stderr (not `tracing`), captured
/// via radiobox_common's `test-support` thread-local hook. `with_default`
/// only ever scoped tracing capture to the calling thread anyway, so this
/// preserves the same "same-thread emission" assumption these tests rely on.
fn voice_intent_spans(lines: &[String]) -> Vec<Value> {
    lines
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

    test_capture_start();
    let app2 = app.clone();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async move {
            let (_status, _json) = post_say_text(app2, "tell me what's currently playing").await;
        });
    });
    let lines = test_capture_take();

    std::env::remove_var("OLLAMA_BASE_URL");

    let spans = voice_intent_spans(&lines);
    assert_eq!(
        spans.len(),
        1,
        "expected one voice.intent span (aggregator path), got {}: lines={:?}",
        spans.len(),
        lines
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

    test_capture_start();
    let app2 = app.clone();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async move {
            let (_status, _json) = post_say_text(app2, "play that bbc thing about climate").await;
        });
    });
    let lines = test_capture_take();

    std::env::remove_var("OLLAMA_BASE_URL");

    let spans = voice_intent_spans(&lines);
    assert_eq!(
        spans.len(),
        1,
        "expected one voice.intent span (scoped path), got {}: lines={:?}",
        spans.len(),
        lines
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

/// The aggregator span's end point is a REAL divergence from the shared
/// `skills::scoped_extract` helper, pinned here so a future migration
/// cannot silently change it: the aggregator ends its `voice.intent` span
/// on the FULL chat→command→resolve result, so a tool call naming an
/// unrecognised station makes the span `ok=false` even though the Ollama
/// round-trip itself succeeded. (`scoped_extract` ends on the chat result
/// alone, which would report `ok=true` here.)
#[tokio::test(flavor = "multi_thread")]
async fn aggregator_span_is_not_ok_when_the_tool_call_fails_to_resolve() {
    let _guard = env_guard();

    let ollama = spawn_ollama_returning_tool(
        "play_live_station",
        json!({
            "station": "radio nowhere at all",
            "heard_text": "tell me what's currently playing"
        }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state);

    test_capture_start();
    let app2 = app.clone();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async move {
            let (_status, _json) = post_say_text(app2, "tell me what's currently playing").await;
        });
    });
    let lines = test_capture_take();

    std::env::remove_var("OLLAMA_BASE_URL");

    let spans = voice_intent_spans(&lines);
    assert_eq!(
        spans.len(),
        1,
        "expected one voice.intent span (aggregator path), got {}: lines={:?}",
        spans.len(),
        lines
    );
    let span = &spans[0];
    assert_eq!(
        span["attrs"]["scope"],
        json!("aggregator"),
        "aggregator path must carry attrs.scope=aggregator; span: {span}"
    );
    assert_eq!(
        span["ok"],
        json!(false),
        "an unresolvable entity must leave the aggregator span not-ok; span: {span}"
    );
}
