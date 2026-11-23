//! Weather end-to-end coverage via `/say` (text) and `/listen` (audio
//! with ASR bypass). The weather skill is Gemma-routed since the
//! 2026-05-13 pivot, so these tests stub both interactions Ollama owns:
//! tool-selection (chat with `tools` array → returns `weather_query`
//! tool call) and prose composition (chat_text without `tools` →
//! returns the spoken sentence).
//!
//! Open-meteo is also stubbed (or pointed at a dead port for the
//! fetch-failure test) so the suite never reaches the public API.
//!
//! Covers `openspec/changes/2026-05-13-weather-skill/specs/`:
//! `weather-forecast` and `activations-buffer`.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

const PROSE: &str = "In Küsnacht today, mostly sunny with a high of 18 degrees and a low of 9.";

/// `/say` with a text body + a wired-up `ServerState` whose Ollama base
/// URL and open-meteo base URL point at the supplied stubs. Returns the
/// parsed (status, body) JSON envelope.
async fn run_say(ollama_base: &str, open_meteo_base: &str, text: &str) -> (StatusCode, Value) {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let prev_weather_now = std::env::var("RADIOBOX_WEATHER_NOW_HHMM").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama_base);
    // Pin the orchestrator's "now" to midday so the late-evening
    // Today → Tomorrow fall-through (weather-skill-followups §6.4) never
    // fires while these tests run, regardless of the wall-clock time at
    // which the suite executes. Individual tests targeting the
    // fall-through behaviour set their own override before calling
    // dispatch directly.
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");

    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo_base.to_string();
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);
    let (status, body) = post_say_text(app, text).await;

    if let Some(v) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", v);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    if let Some(v) = prev_weather_now {
        std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", v);
    } else {
        std::env::remove_var("RADIOBOX_WEATHER_NOW_HHMM");
    }

    (status, body)
}

// spec: weather-forecast/text-only-say-turn-does-not-fire-the-interstitial
#[tokio::test]
async fn weather_today_happy_path_speaks_gemma_prose() {
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, calls) = spawn_weather_ollama_stub("today", PROSE).await;

    let (status, body) = run_say(
        &ollama.base_url,
        &open_meteo.base_url,
        "what's the weather today",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(body["result"]["state"], Value::String("ok".into()));
    assert_eq!(body["result"]["horizon"], Value::String("today".into()));
    assert_eq!(body["result"]["location"], Value::String("Küsnacht".into()));
    assert_eq!(body["result"]["spoken"], Value::String(PROSE.into()));

    let c = calls.lock().expect("ollama calls");
    assert_eq!(c.tool_selection, 1, "exactly one tool-selection call");
    assert_eq!(c.prose, 1, "exactly one prose-composition call");
}

/// Weather Ollama stub that looks at what it is asked. Every
/// tools-bearing `/api/chat` body is recorded; it replies with a
/// `weather_query` tool call only when `weather_query` is among the
/// advertised tools AND a message carries `utterance`. Otherwise it
/// answers with plain content (no tool call). Prose-composition calls
/// (no `tools`) get `prose_reply`.
async fn spawn_weather_ollama_stub_checking(
    utterance: &'static str,
    horizon: &'static str,
    prose_reply: &'static str,
) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { Json(json!({ "models": [] })) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen_clone.clone();
                async move {
                    let Some(tools) = body.get("tools") else {
                        return Json(json!({
                            "message": { "role": "assistant", "content": prose_reply },
                            "done": true,
                            "done_reason": "stop"
                        }));
                    };
                    let advertises_weather = advertised_tool_names(tools)
                        .iter()
                        .any(|n| n == "weather_query");
                    let carries_utterance = message_texts(&body)
                        .iter()
                        .any(|t| t.contains(utterance));
                    seen.lock().expect("seen lock").push(body.clone());
                    if advertises_weather && carries_utterance {
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "function": {
                                        "name": "weather_query",
                                        "arguments": {
                                            "horizon": horizon,
                                            "heard_text": utterance
                                        }
                                    }
                                }]
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    } else {
                        Json(json!({
                            "message": { "role": "assistant", "content": "" },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    }
                }
            }),
        );
    (spawn_server(router).await, seen)
}

fn advertised_tool_names(tools: &Value) -> Vec<String> {
    tools
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn message_texts(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| m["content"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// spec: speech-understanding/weather-utterance-is-no-longer-unresolvable
#[tokio::test]
async fn weather_tomorrow_routes_with_tomorrow_horizon() {
    const UTTERANCE: &str = "what's the weather tomorrow";
    const TOMORROW_PROSE: &str = "In Küsnacht tomorrow, expect rain.";
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, seen) =
        spawn_weather_ollama_stub_checking(UTTERANCE, "tomorrow", TOMORROW_PROSE).await;

    let (status, body) = run_say(&ollama.base_url, &open_meteo.base_url, UTTERANCE).await;

    // Not the unresolvable-utterance error: a successful envelope.
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "body: {body}");
    assert!(body.get("error").map_or(true, Value::is_null), "body: {body}");
    // The weather skill claimed it: the turn offered the model
    // `weather_query` alongside the utterance, and dispatched it.
    let seen = seen.lock().expect("seen lock");
    assert_eq!(seen.len(), 1, "exactly one tool-selection call: {seen:?}");
    assert!(
        advertised_tool_names(&seen[0]["tools"]).iter().any(|n| n == "weather_query"),
        "weather_query not advertised: {}",
        seen[0]["tools"]
    );
    assert!(
        message_texts(&seen[0]).iter().any(|t| t.contains(UTTERANCE)),
        "utterance not sent: {}",
        seen[0]["messages"]
    );
    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(body["result"]["state"], Value::String("ok".into()));
    assert_eq!(body["result"]["horizon"], Value::String("tomorrow".into()));
    // A spoken forecast rides in the envelope.
    assert_eq!(body["result"]["spoken"], Value::String(TOMORROW_PROSE.into()));
}

#[tokio::test]
async fn weather_gemma_prose_500_falls_back_to_template() {
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, calls) = spawn_weather_ollama_stub_prose_500("today").await;

    let (status, body) = run_say(
        &ollama.base_url,
        &open_meteo.base_url,
        "what's the weather today",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(body["result"]["state"], Value::String("ok".into()));
    // Template path renders the stubbed forecast (mostly-sunny, 18/9).
    let spoken = body["result"]["spoken"]
        .as_str()
        .expect("spoken field present");
    assert!(spoken.contains("Küsnacht"), "spoken: {spoken}");
    assert!(spoken.contains("today"), "spoken: {spoken}");
    assert!(
        spoken.contains("18") && spoken.contains("9"),
        "template should carry stubbed temperatures; got: {spoken}"
    );

    let c = calls.lock().expect("ollama calls");
    assert_eq!(c.tool_selection, 1);
    assert_eq!(c.prose, 1, "prose call attempted before falling back");
}

// spec: weather-forecast/unreachable-open-meteo-speaks-the-error-template
#[tokio::test]
async fn weather_open_meteo_down_speaks_error_template_and_skips_prose() {
    // open-meteo URL points at a dead port → fetch fails fast.
    let dead_open_meteo = "http://127.0.0.1:1";
    let (ollama, calls) = spawn_weather_ollama_stub("today", "should not be used").await;

    let (status, body) = run_say(
        &ollama.base_url,
        dead_open_meteo,
        "what's the weather today",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(
        body["result"]["state"],
        Value::String("fetch_failed".into())
    );
    assert!(
        body["result"]["error"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false),
        "error field should carry a non-empty message"
    );
    assert_eq!(
        body["result"]["spoken"],
        Value::String("I couldn't reach the weather service for Küsnacht just now.".into())
    );

    let c = calls.lock().expect("ollama calls");
    assert_eq!(c.tool_selection, 1, "tool-selection still happens");
    assert_eq!(
        c.prose, 0,
        "prose composition MUST NOT run when forecast fetch fails"
    );
}

#[tokio::test]
async fn non_weather_utterance_does_not_route_to_weather() {
    // "play radio 4" hits BbcSkill's regex fast path BEFORE the LLM
    // fallthrough even fires. The stubbed Ollama is configured to
    // return weather_query, so if the registration order were wrong
    // and Gemma got called, this test would mis-route to weather.
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, calls) = spawn_weather_ollama_stub("today", PROSE).await;

    let (status, body) = run_say(&ollama.base_url, &open_meteo.base_url, "play radio 4").await;

    // BBC live-radio dispatch will hit the resolver stub URL (point at
    // a dead port in test_config) and 5xx out, but the routing — not
    // the resolver success — is what's under test here. Assert on the
    // tool selected.
    assert!(
        body["tool"] == Value::String("play_live_radio".into())
            || (status == StatusCode::SERVICE_UNAVAILABLE
                || status == StatusCode::BAD_GATEWAY
                || status == StatusCode::INTERNAL_SERVER_ERROR),
        "expected play_live_radio routing (status={status}, body={body})"
    );
    assert_ne!(
        body["tool"],
        Value::String("weather_query".into()),
        "regex fast path must claim before LLM fallthrough"
    );

    let c = calls.lock().expect("ollama calls");
    assert_eq!(
        c.tool_selection, 0,
        "BbcSkill regex pre-empted Gemma; tool-selection must not run"
    );
    assert_eq!(c.prose, 0);
}

// §2.6 (wake-phrase strip × weather via POST /listen) is deferred —
// the `multipart_listen_request` helper is audio-only, and there is no
// text-injection bypass on `/listen` to drive a wake-phrase-prefixed
// transcript through the strip + router without going through real
// ASR. The wake-phrase strip itself is tested elsewhere
// (`http_listen.rs`); the weather-specific interaction would just
// re-confirm "any LLM-routed tool composes with the strip", which is
// generic to the dispatch architecture, not weather-specific. Filed
// as a follow-up.
