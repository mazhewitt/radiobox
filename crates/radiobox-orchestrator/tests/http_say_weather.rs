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

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;

const PROSE: &str = "In Küsnacht today, mostly sunny with a high of 18 degrees and a low of 9.";

/// `/say` with a text body + a wired-up `ServerState` whose Ollama base
/// URL and open-meteo base URL point at the supplied stubs. Returns the
/// parsed (status, body) JSON envelope.
async fn run_say(ollama_base: &str, open_meteo_base: &str, text: &str) -> (StatusCode, Value) {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let prev_open_meteo = std::env::var("OPEN_METEO_BASE_URL").ok();
    let prev_weather_now = std::env::var("RADIOBOX_WEATHER_NOW_HHMM").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama_base);
    std::env::set_var("OPEN_METEO_BASE_URL", open_meteo_base);
    // Pin the orchestrator's "now" to midday so the late-evening
    // Today → Tomorrow fall-through (weather-skill-followups §6.4) never
    // fires while these tests run, regardless of the wall-clock time at
    // which the suite executes. Individual tests targeting the
    // fall-through behaviour set their own override before calling
    // dispatch directly.
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");

    let cfg = test_config();
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);
    let (status, body) = post_say_text(app, text).await;

    if let Some(v) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", v);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    if let Some(v) = prev_open_meteo {
        std::env::set_var("OPEN_METEO_BASE_URL", v);
    } else {
        std::env::remove_var("OPEN_METEO_BASE_URL");
    }
    if let Some(v) = prev_weather_now {
        std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", v);
    } else {
        std::env::remove_var("RADIOBOX_WEATHER_NOW_HHMM");
    }

    (status, body)
}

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

#[tokio::test]
async fn weather_tomorrow_routes_with_tomorrow_horizon() {
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, _calls) =
        spawn_weather_ollama_stub("tomorrow", "In Küsnacht tomorrow, expect rain.").await;

    let (status, body) = run_say(
        &ollama.base_url,
        &open_meteo.base_url,
        "what's the weather tomorrow",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(body["result"]["horizon"], Value::String("tomorrow".into()));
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
