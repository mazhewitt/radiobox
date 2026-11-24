//! §6.6 end-to-end: a late-evening Today query falls through to Tomorrow,
//! and the Gemma prose call is made with the Tomorrow system prompt and
//! tomorrow's 24-hour hourly slice.

use axum::extract::RawQuery;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_voice::skill::IntentVia;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

use super::channel_fixtures::{test_config, weather_today_command};
use super::channel_mocks::{canned_today_body, spawn, spawn_satellite_202};
use super::clock;
use super::dispatch::dispatch_weather;
use super::prompts::WEATHER_PROSE_SYSTEM_TOMORROW;
use crate::server::ServerState;
use crate::skills::{Channel, OrchestratorContext};

/// Two-day open-meteo body (today 2026-05-12 + tomorrow 2026-05-13) with
/// 48 hourly entries, as served for a `forecast_days=2` request.
fn two_day_body() -> Value {
    let hours: Vec<String> = ["2026-05-12", "2026-05-13"]
        .iter()
        .flat_map(|d| (0..24).map(move |h| format!("{d}T{h:02}:00")))
        .collect();
    json!({
        "daily": {
            "time": ["2026-05-12", "2026-05-13"],
            "temperature_2m_max": [18.5, 21.0],
            "temperature_2m_min": [9.1, 10.0],
            "precipitation_sum": [0.0, 1.5],
            "weather_code": [1, 61]
        },
        "current_weather": {
            "time": "2026-05-12T23:45",
            "temperature": 11.0,
            "weathercode": 2
        },
        "hourly": {
            "time": hours,
            "temperature_2m": vec![12.0; 48],
            "precipitation": vec![0.0; 48],
            "weather_code": vec![1u32; 48],
            "apparent_temperature": vec![11.5; 48]
        }
    })
}

/// Open-meteo stub: `forecast_days=2` gets the two-day body, anything else
/// the one-day Today body.
async fn spawn_open_meteo_by_days() -> String {
    let router = Router::new().route(
        "/v1/forecast",
        get(|RawQuery(q): RawQuery| async move {
            if q.unwrap_or_default().contains("forecast_days=2") {
                Json(two_day_body())
            } else {
                Json(canned_today_body())
            }
        }),
    );
    spawn(router).await
}

/// Ollama stub that records every `/api/chat` request body.
async fn spawn_ollama_recording() -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let tracked = seen.clone();
    let router = Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                tracked.lock().unwrap().push(body);
                Json(json!({"message": {"role": "assistant", "content": "Tomorrow looks wet."}}))
            }
        }),
    );
    (spawn(router).await, seen)
}

// spec: weather-forecast/late-evening-today-query-falls-through-to-tomorrow
#[tokio::test]
async fn late_evening_today_query_composes_tomorrow_prose_from_tomorrows_24_hours() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let om_url = spawn_open_meteo_by_days().await;
    let (ollama_url, chats) = spawn_ollama_recording().await;

    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    let mut state = ServerState::new(cfg).unwrap();
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(VoiceConfig {
        ollama_base_url: ollama_url,
        ..VoiceConfig::default()
    });

    // Thread-local clock pin (see clock.rs): 23:45 leaves no remaining
    // hourly slot today in the canned Today body (hours 00..=23).
    clock::tests_now_hhmm::set(23, 45);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let outcome = dispatch_weather(&ctx, &weather_today_command(), IntentVia::Llm).await;
    clock::tests_now_hhmm::clear();
    let outcome = outcome.expect("dispatch_weather succeeds");

    let chats = chats.lock().unwrap().clone();
    assert_eq!(chats.len(), 1, "exactly one Gemma prose call; got {chats:?}");
    let messages = chats[0]["messages"].as_array().expect("messages array");
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(
        messages[0]["content"].as_str(),
        Some(WEATHER_PROSE_SYSTEM_TOMORROW),
        "prose must be composed with the Tomorrow system prompt"
    );
    assert_eq!(messages[1]["role"], "user");
    let user: Value = serde_json::from_str(messages[1]["content"].as_str().unwrap())
        .expect("user content is JSON");
    assert_eq!(user["horizon"], "tomorrow");
    let times: Vec<&str> = user["hourly"]["time"]
        .as_array()
        .expect("hourly.time array")
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    let expected: Vec<String> = (0..24).map(|h| format!("2026-05-13T{h:02}:00")).collect();
    assert_eq!(times, expected, "payload must carry tomorrow's 24-hour slice");

    assert_eq!(outcome.activation_args["horizon"], "today");
    assert_eq!(outcome.result["horizon"], "tomorrow");
    assert_eq!(outcome.result["spoken"], "Tomorrow looks wet.");
}
