//! Router registration order regression tests for weather (§6 of the
//! [weather-skill task list](../../../openspec/changes/2026-05-13-weather-skill/tasks.md)).
//!
//! Post-pivot architecture: weather is Gemma-routed (no closed-vocab
//! regex). The router list is `[StopEverything, Timer,
//! PlaybackControl, NowPlaying, ShoppingList, Bbc]` followed by
//! `LlmFallthroughSkill` as the fallthrough. The load-bearing
//! invariants this file guards against regression are:
//!
//! 1. **Weather routes through LlmFallthroughSkill.** A weather
//!    utterance must reach Gemma and resolve to `weather_query`.
//! 2. **Closed-vocab regex skills pre-empt the LLM fallthrough.** For
//!    every non-weather utterance that should be claimed by a regex
//!    skill (StopEverything / Timer / PlaybackControl / NowPlaying /
//!    ShoppingList / Bbc live-station), the Ollama stub's tool-
//!    selection counter must stay at 0 — proving the closed-vocab
//!    skill claimed before the fallthrough ever fired.
//!
//! The Ollama stub is configured to return `weather_query` for any
//! tool-selection request. If a non-weather utterance reaches the
//! fallthrough, the stub would mis-route it to weather; the counter
//! assertion catches this even when the downstream dispatch (resolver,
//! whatsapp) is unreachable in the test environment.

mod http_common;

use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;

async fn run_say_with_stubs(
    text: &str,
    ollama_base: &str,
    open_meteo_base: &str,
) -> (axum::http::StatusCode, Value) {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let prev_open_meteo = std::env::var("OPEN_METEO_BASE_URL").ok();
    let prev_weather_now = std::env::var("RADIOBOX_WEATHER_NOW_HHMM").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama_base);
    std::env::set_var("OPEN_METEO_BASE_URL", open_meteo_base);
    // Pin "now" to midday so the late-evening Today→Tomorrow
    // fall-through (weather-skill-followups §6.4) never fires here.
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
async fn weather_utterance_routes_through_llm_fallthrough_to_weather_query() {
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, calls) = spawn_weather_ollama_stub("today", "Today, sunny.").await;

    let (_status, body) = run_say_with_stubs(
        "what's the weather today",
        &ollama.base_url,
        &open_meteo.base_url,
    )
    .await;

    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(body["result"]["horizon"], Value::String("today".into()));

    let c = calls.lock().expect("ollama calls");
    assert_eq!(
        c.tool_selection, 1,
        "weather utterance must reach LlmFallthrough → Gemma"
    );
    assert_eq!(c.prose, 1, "prose composition must follow tool selection");
}

/// §6.1 + §6.3 fused: for every non-weather utterance that one of the
/// closed-vocab regex skills (or BbcSkill's live-station regex)
/// claims, the Ollama tool-selection stub must stay untouched. This is
/// the load-bearing routing invariant — if a future reorder of the
/// skill list breaks it, weather (the only thing the stub returns)
/// would mis-claim these utterances and this test would fail.
#[tokio::test]
async fn closed_vocab_skills_preempt_llm_fallthrough() {
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, calls) = spawn_weather_ollama_stub("today", "should not be used").await;

    // Each entry: (utterance, label-for-failure-context). Routing is
    // claimed by:
    //   "play radio 4"                  → BbcSkill regex (live-station)
    //   "stop everything"               → StopEverythingSkill regex
    //   "set a five minute timer"       → TimerSkill regex (start_timer)
    //   "add bread to the shopping list"→ ShoppingListSkill regex
    //   "what's playing"                → NowPlayingSkill regex
    //   "pause"                         → PlaybackControlSkill regex
    let cases: &[(&str, &str)] = &[
        ("play radio 4", "BbcSkill regex / live-station"),
        ("stop everything", "StopEverythingSkill regex"),
        ("set a five minute timer", "TimerSkill regex / start_timer"),
        (
            "add bread to the shopping list",
            "ShoppingListSkill regex / add_to_shopping_list",
        ),
        ("what's playing", "NowPlayingSkill regex"),
        ("pause", "PlaybackControlSkill regex"),
    ];

    for (utt, label) in cases {
        // Snapshot the counters before the call so we can assert the
        // delta from this turn alone.
        let before = {
            let c = calls.lock().expect("ollama calls");
            (c.tool_selection, c.prose)
        };

        let _ = run_say_with_stubs(utt, &ollama.base_url, &open_meteo.base_url).await;

        let after = {
            let c = calls.lock().expect("ollama calls");
            (c.tool_selection, c.prose)
        };

        assert_eq!(
            after.0, before.0,
            "[{label}] '{utt}' should be claimed by the closed-vocab regex; \
             instead it reached the LLM fallthrough"
        );
        assert_eq!(
            after.1, before.1,
            "[{label}] '{utt}' should not trigger a prose composition call"
        );
    }
}
