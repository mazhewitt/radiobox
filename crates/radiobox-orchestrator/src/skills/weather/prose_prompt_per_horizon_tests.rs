//! Gemma prose composition per horizon: `dispatch_weather` sends Ollama
//! `/api/chat` the horizon's system prompt plus the horizon's user-content
//! payload. Each test drives a full dispatch against a mock open-meteo and
//! a capturing Ollama stub, then reads the captured chat request.

use std::sync::{Arc, Mutex};

use axum::routing::post;
use axum::{Json, Router};
use radiobox_voice::skill::IntentVia;
use radiobox_voice::{ResolvedCommand, ResolvedPlayable, VoiceConfig};
use serde_json::{json, Value};

use super::channel_fixtures::test_config;
use super::channel_mocks::{canned_today_body, spawn, spawn_open_meteo, spawn_satellite_202};
use super::clock::tests_now_hhmm;
use super::dispatch::dispatch_weather;
use super::prompts::{
    WEATHER_PROSE_SYSTEM_TODAY, WEATHER_PROSE_SYSTEM_TOMORROW, WEATHER_PROSE_SYSTEM_WEEK,
};
use crate::server::ServerState;
use crate::skills::{Channel, OrchestratorContext};

/// Ollama stub that records every `/api/chat` request body and answers
/// with a fixed prose message.
async fn spawn_capturing_ollama() -> (String, Arc<Mutex<Vec<Value>>>) {
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let tracked = bodies.clone();
    let router = Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                tracked.lock().unwrap().push(body);
                Json(json!({
                    "message": {"role": "assistant", "content": "Mild and dry."},
                    "done": true
                }))
            }
        }),
    );
    (spawn(router).await, bodies)
}

fn weather_command(horizon: &str) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::WeatherQuery {
            horizon: horizon.to_string(),
            location: None,
        },
        heard_text: "what's the weather".to_string(),
    }
}

/// Run one `/say`-channel dispatch for `horizon` against `open_meteo_body`
/// and return the (system, parsed user-content) pair Gemma was sent.
async fn dispatch_and_capture_chat(horizon: &str, open_meteo_body: Value) -> (String, Value) {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (om_url, _om_count) = spawn_open_meteo(open_meteo_body).await;
    let (ollama_url, bodies) = spawn_capturing_ollama().await;

    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    let mut state = ServerState::new(cfg).unwrap();
    let voice = VoiceConfig {
        ollama_base_url: ollama_url,
        ..VoiceConfig::default()
    };
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(voice);
    let ctx = OrchestratorContext::with_channel(state, Channel::Say);

    let outcome = dispatch_weather(&ctx, &weather_command(horizon), IntentVia::Llm)
        .await
        .expect("dispatch succeeds");
    assert_eq!(outcome.result["spoken"], "Mild and dry.", "Gemma prose must be used");

    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1, "exactly one Gemma chat call");
    let messages = bodies[0]["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[1]["role"], "user");
    let system = messages[0]["content"].as_str().unwrap().to_string();
    let user: Value =
        serde_json::from_str(messages[1]["content"].as_str().unwrap()).expect("user JSON");
    (system, user)
}

fn hourly_times(block: &Value) -> Vec<String> {
    block["time"]
        .as_array()
        .expect("hourly time array")
        .iter()
        .map(|t| t.as_str().unwrap().to_string())
        .collect()
}

// spec: weather-forecast/today-prose-carries-current-weather-and-a-from-now-hourly-slice
#[tokio::test]
async fn today_prose_sends_today_prompt_current_weather_and_from_now_slice() {
    // current_weather.time is 15:00 in canned_today_body; pin the local
    // clock to the same hour (thread-local, so no other test sees it).
    tests_now_hhmm::set(15, 0);
    let (system, user) = dispatch_and_capture_chat("today", canned_today_body()).await;
    tests_now_hhmm::clear();

    assert_eq!(system, WEATHER_PROSE_SYSTEM_TODAY);
    assert_eq!(user["current_weather"]["time"], "2026-05-12T15:00");
    assert_eq!(user["current_weather"]["temperature"], 16.4);
    let times = hourly_times(&user["hourly_from_now"]);
    let expected: Vec<String> = (15..24).map(|h| format!("2026-05-12T{h:02}:00")).collect();
    assert_eq!(times, expected, "only today's entries from 15:00 on");
}

// spec: weather-forecast/tomorrow-prose-carries-tomorrow-s-24-hour-slice-and-no-current-weather
#[tokio::test]
async fn tomorrow_prose_sends_tomorrow_prompt_and_24h_slice_without_current_weather() {
    let mut hours: Vec<String> = (0..24).map(|h| format!("2026-05-12T{h:02}:00")).collect();
    hours.extend((0..24).map(|h| format!("2026-05-13T{h:02}:00")));
    let body = json!({
        "daily": {
            "time": ["2026-05-12", "2026-05-13"],
            "temperature_2m_max": [18.5, 19.2],
            "temperature_2m_min": [9.1, 10.3],
            "precipitation_sum": [0.0, 1.2],
            "weather_code": [1, 80]
        },
        "current_weather": {"time": "2026-05-12T15:00", "temperature": 16.4, "weathercode": 2},
        "hourly": {
            "time": hours,
            "temperature_2m": vec![12.0; 48],
            "precipitation": vec![0.0; 48],
            "weather_code": vec![1u32; 48],
            "apparent_temperature": vec![11.5; 48]
        }
    });
    let (system, user) = dispatch_and_capture_chat("tomorrow", body).await;

    assert_eq!(system, WEATHER_PROSE_SYSTEM_TOMORROW);
    let times = hourly_times(&user["hourly"]);
    let expected: Vec<String> = (0..24).map(|h| format!("2026-05-13T{h:02}:00")).collect();
    assert_eq!(times, expected, "tomorrow's 24-hour slice only");
    let obj = user.as_object().unwrap();
    assert!(!obj.contains_key("current_weather"), "no current_weather: {user}");
}

// spec: weather-forecast/thisweek-prose-carries-5-day-daily-aggregates-only
#[tokio::test]
async fn this_week_prose_sends_week_prompt_and_five_daily_aggregates_only() {
    let body = json!({
        "daily": {
            "time": ["2026-05-12", "2026-05-13", "2026-05-14", "2026-05-15", "2026-05-16"],
            "temperature_2m_max": [18.4, 19.2, 16.0, 14.4, 17.1],
            "temperature_2m_min": [9.1, 10.3, 8.7, 7.2, 9.8],
            "precipitation_sum": [0.0, 1.2, 4.5, 6.7, 0.3],
            "weather_code": [1, 80, 61, 63, 2]
        }
    });
    let (system, user) = dispatch_and_capture_chat("this_week", body).await;

    assert_eq!(system, WEATHER_PROSE_SYSTEM_WEEK);
    assert_eq!(user["days"].as_array().expect("daily array").len(), 5);
    let obj = user.as_object().unwrap();
    for key in obj.keys() {
        assert!(
            !key.contains("hourly") && !key.contains("current"),
            "ThisWeek payload must carry no hourly/current data; got key {key}: {user}"
        );
    }
}
