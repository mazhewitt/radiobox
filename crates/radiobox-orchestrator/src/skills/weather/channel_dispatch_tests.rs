//! End-to-end tests for the §5 channel-gated interstitial dispatch.
//! These build a real `ServerState` with mocked satellite + open-meteo
//! HTTP endpoints, then drive `dispatch_weather` and assert which
//! satellite calls actually happen.

use radiobox_voice::skill::IntentVia;

use super::channel_fixtures::{build_state, weather_today_command};
use super::channel_mocks::{
    canned_today_body, spawn_open_meteo, spawn_satellite_202, spawn_satellite_404,
};
use super::clock;
use super::dispatch::dispatch_weather;
use crate::skills::{Channel, OrchestratorContext};

/// §5.3: a Voice-channel weather dispatch records exactly one
/// `weather_fetching` id on the satellite before the open-meteo
/// fetch is attempted.
#[tokio::test]
async fn voice_channel_fires_interstitial_exactly_once() {
    let (sat_url, sat_calls) = spawn_satellite_202().await;
    let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state(sat_url, &om_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_today_command();

    let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed on a healthy fetch");

    let recorded = sat_calls.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec!["weather_fetching".to_string()],
        "Voice turn must fire exactly the weather_fetching interstitial"
    );
    assert!(
        *om_count.lock().unwrap() >= 1,
        "open-meteo must be hit (one or more times depending on fall-through)"
    );
}

/// §5.4: a Say-channel weather dispatch records ZERO satellite calls
/// — no interstitial, no prose-side `dispatch_confirmation` traffic.
// spec: weather-forecast/text-only-say-turn-does-not-fire-the-interstitial
#[tokio::test]
async fn say_channel_records_zero_satellite_calls() {
    let (sat_url, sat_calls) = spawn_satellite_202().await;
    let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state(sat_url, &om_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Say);
    let cmd = weather_today_command();

    let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather succeeds for /say too");

    let recorded = sat_calls.lock().unwrap().clone();
    assert!(
        recorded.is_empty(),
        "Say turn must NOT touch the satellite at all; got {recorded:?}"
    );
    assert!(
        *om_count.lock().unwrap() >= 1,
        "open-meteo is still fetched for /say so the response body carries prose"
    );
}

/// §5 spec scenario: WhatsApp-channel turns must also skip the
/// interstitial. Mirrors the Say-channel test against
/// `Channel::Whatsapp`.
#[tokio::test]
async fn whatsapp_channel_records_zero_satellite_calls() {
    let (sat_url, sat_calls) = spawn_satellite_202().await;
    let (om_url, _om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state(sat_url, &om_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Whatsapp);
    let cmd = weather_today_command();

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather succeeds for WhatsApp too");

    // .scratch/spec-trace-followups/17: the prose is the answer, and the
    // WhatsApp fan-out only sends `confirmation` or `reply_text`. Weather
    // returns `confirmation: None`, so the prose must ride in `reply_text`
    // or the asker in the chat hears nothing back.
    assert!(outcome.confirmation.is_none());
    let spoken = outcome.result["spoken"].as_str().expect("result.spoken");
    assert_eq!(outcome.reply_text.as_deref(), Some(spoken));

    assert!(
        sat_calls.lock().unwrap().is_empty(),
        "Whatsapp turn must NOT touch the satellite at all; got {:?}",
        sat_calls.lock().unwrap()
    );
}

/// §6.6 end-to-end: with `RADIOBOX_WEATHER_NOW_HHMM=23:45`,
/// `dispatch_weather` falls through Today → Tomorrow and the outcome
/// envelope records `result.horizon = "tomorrow"` while
/// `activation_args.horizon` stays `"today"` (the user-stated horizon).
#[tokio::test]
async fn late_evening_today_falls_through_to_tomorrow_via_env_override() {
    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state(sat_url, &om_url);

    // Pin the clock via the THREAD-LOCAL override, not the
    // `RADIOBOX_WEATHER_NOW_HHMM` env var: the env var is process-global
    // and read at dispatch time, so setting it here leaked 23:45 into
    // every other weather test with a dispatch concurrently in flight —
    // each did its own tomorrow refetch and flaked its open-meteo
    // call-count assertion. `#[tokio::test]` runs this dispatch on this
    // thread, so the thread-local is visible here and nowhere else.
    clock::tests_now_hhmm::set(23, 45);

    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_today_command();
    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed under the clock override");

    clock::tests_now_hhmm::clear();

    assert_eq!(
        outcome.result["horizon"], "tomorrow",
        "result.horizon must reflect the served horizon (Tomorrow)"
    );
    assert_eq!(
        outcome.activation_args["horizon"], "today",
        "activation_args.horizon must record what the user asked for (Today)"
    );
    // open-meteo was hit twice: once for the initial Today fetch,
    // once for the Tomorrow refetch.
    assert_eq!(
        *om_count.lock().unwrap(),
        2,
        "the late-evening fall-through must trigger a second open-meteo fetch"
    );
}

/// §5.5: a satellite 404 on `/play-canned/weather_fetching` does NOT
/// prevent the open-meteo fetch nor the prose-dispatch path. The
/// outcome still carries a real forecast.
#[tokio::test]
async fn satellite_404_does_not_block_the_fetch() {
    let (sat_url, sat_calls) = spawn_satellite_404().await;
    let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
    let state = build_state(sat_url, &om_url);
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let cmd = weather_today_command();

    let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
        .await
        .expect("dispatch_weather must complete despite satellite 404");

    // The satellite was hit (404), open-meteo was hit, and the outcome
    // envelope reports `state: "ok"` carrying real data — not the
    // fetch_failed branch.
    assert_eq!(
        sat_calls.lock().unwrap().clone(),
        vec!["weather_fetching".to_string()]
    );
    assert!(*om_count.lock().unwrap() >= 1);
    assert_eq!(outcome.result["state"], "ok");
    assert!(outcome.result["spoken"].is_string());
}

/// Ollama stub whose `/api/chat` answers at once with `content`.
async fn spawn_ollama_answering(content: &'static str) -> String {
    use axum::routing::post;
    use axum::{Json, Router};
    let router = Router::new().route(
        "/api/chat",
        post(move || async move {
            Json(serde_json::json!({
                "message": {"role": "assistant", "content": content}
            }))
        }),
    );
    super::channel_mocks::spawn(router).await
}

/// Ollama stub whose `/api/chat` fails at once (500), forcing the template.
async fn spawn_ollama_failing() -> String {
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::Router;
    let router = Router::new().route(
        "/api/chat",
        post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
    );
    super::channel_mocks::spawn(router).await
}

/// Drives a Voice-channel weather turn with Gemma at `ollama_url` and TTS
/// pointed at a recording Piper stub; returns the outcome, the texts Piper
/// was asked to speak, and the household location name.
async fn voice_turn_with_ollama(
    ollama_url: String,
) -> (crate::skills::SkillOutcome, Vec<String>, String) {
    use super::channel_fixtures::test_config;
    use super::channel_mocks::spawn_piper;
    use crate::server::ServerState;
    use radiobox_voice::VoiceConfig;
    use std::sync::Arc;

    let (sat_url, _sat_calls) = spawn_satellite_202().await;
    let (om_url, _om_count) = spawn_open_meteo(canned_today_body()).await;
    let (piper_url, piper_spoken) = spawn_piper().await;

    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let mut state = ServerState::new(cfg).unwrap();
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(VoiceConfig {
        ollama_base_url: ollama_url,
        ..VoiceConfig::default()
    });
    let location = state.preferences.weather.location.name.clone();

    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
    let outcome = dispatch_weather(&ctx, &weather_today_command(), IntentVia::Llm)
        .await
        .expect("dispatch_weather succeeds");
    let spoken = piper_spoken.lock().unwrap().clone();
    (outcome, spoken, location)
}

/// Voice turn, for both prose sources (Gemma-composed and template): the
/// prose is spoken exactly once via `dispatch_confirmation` (Piper
/// `/speak`) and the outcome carries `confirmation: None`, so the router —
/// which speaks only `outcome.confirmation` — renders nothing a second time.
// spec: weather-forecast/skill-speaks-via-dispatch-confirmation-and-returns-confirmation-none
#[tokio::test]
async fn voice_prose_is_spoken_once_via_dispatch_confirmation_and_confirmation_is_none() {
    // Gemma-composed prose.
    const GEMMA: &str = "Gemma says: a bright, mild day ahead with plenty of sun.";
    let (outcome, spoken, _) = voice_turn_with_ollama(spawn_ollama_answering(GEMMA).await).await;
    assert_eq!(outcome.result["state"], "ok");
    assert_eq!(outcome.result["spoken"].as_str(), Some(GEMMA));
    assert_eq!(spoken, vec![GEMMA.to_string()], "Gemma prose spoken exactly once");
    assert!(outcome.confirmation.is_none(), "Gemma path: confirmation must be None");

    // Template prose (Gemma fails).
    let (outcome, spoken, location) = voice_turn_with_ollama(spawn_ollama_failing().await).await;
    let template =
        format!("In {location} today, the high is 19 degrees, low 9, with mostly sunny.");
    assert_eq!(outcome.result["state"], "ok");
    assert_eq!(outcome.result["spoken"].as_str(), Some(template.as_str()));
    assert_eq!(spoken, vec![template], "template prose spoken exactly once");
    assert!(outcome.confirmation.is_none(), "template path: confirmation must be None");
}
