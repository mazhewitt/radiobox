//! weather-forecast: the six household non-weather commands each route to
//! their own tool via `/say`, and the weather skill never runs for them.
//!
//! The Ollama stub is adversarial: every tool-bearing chat call answers
//! `weather_query`. So a command that leaked to the LLM aggregator would
//! mis-route to weather and fail the tool assertion. The open-meteo stub
//! counts forecast requests: `weather::dispatch_weather` is the only
//! caller of open-meteo, so zero requests means it was never invoked.

mod http_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::routing::get;
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};

async fn spawn_counting_open_meteo_stub() -> (TestServer, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let router = Router::new().route(
        "/v1/forecast",
        get(move || {
            let hits = hits_clone.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                Json(json!({}))
            }
        }),
    );
    (spawn_server(router).await, hits)
}

async fn say_with_stubs(ollama_base: &str, open_meteo_base: &str, text: &str) -> Value {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama_base);

    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo_base.to_string();
    let state = ServerState::new(cfg).expect("server state");
    let (_status, body) = post_say_text(router(state), text).await;

    if let Some(v) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", v);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    body
}

// spec: weather-forecast/non-weather-utterances-do-not-invoke-weather-query
#[tokio::test]
async fn non_weather_utterances_route_to_their_own_tool_and_never_fetch_weather() {
    let cases = [
        ("play radio 4", "play_live_radio"),
        ("stop everything", "stop_everything"),
        ("set a five minute timer", "start_timer"),
        ("add bread to the shopping list", "add_to_shopping_list"),
        ("what's playing", "now_playing"),
        ("pause", "playback_control"),
    ];
    for (utterance, expected_tool) in cases {
        let (open_meteo, forecast_hits) = spawn_counting_open_meteo_stub().await;
        let (ollama, _calls) = spawn_weather_ollama_stub("today", "sunny").await;

        let body = say_with_stubs(&ollama.base_url, &open_meteo.base_url, utterance).await;

        assert_eq!(
            body["tool"],
            Value::String(expected_tool.into()),
            "{utterance:?} must route to {expected_tool} (body={body})"
        );
        assert_eq!(
            forecast_hits.load(Ordering::SeqCst),
            0,
            "{utterance:?} must not invoke the weather skill's forecast fetch"
        );
    }
}
