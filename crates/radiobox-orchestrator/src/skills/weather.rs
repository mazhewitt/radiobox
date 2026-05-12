//! WeatherSkill — closed-vocab weather queries answered with a short
//! English sentence composed by Gemma from open-meteo's structured
//! forecast (MeteoSwiss ICON-CH model).
//!
//! This is the first skill in Radiobox where Gemma produces free-form
//! prose rather than a tool call. Failures (open-meteo timeout, Gemma
//! error, empty response) fall back to a deterministic English template
//! so the user always hears something. The speech path reuses
//! `dispatch_confirmation` (the same seam ShoppingListSkill uses for
//! variable-length text).
//!
//! Default location lives in [`crate::preferences::Preferences`]
//! (a JSON file at `$RADIOBOX_PREFERENCES_PATH`, Zürich by default).

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use radiobox_voice::skill::{IntentVia, Skill, SkillFailure, SkillOutcome, Utterance};
use radiobox_voice::{ollama, VoiceConfig};
use regex::Regex;
use serde_json::json;
use tracing::warn;

use super::shared::normalise_utterance;
use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::preferences::Preferences;
use crate::weather_client::{Forecast, Horizon, WeatherClient};

const WEATHER_PROSE_SYSTEM: &str = concat!(
    "You are a household voice assistant. Given a structured weather forecast as JSON, ",
    "produce a single short spoken sentence (one or two clauses, British English, no ",
    "markdown, no emoji, no lists, no quotation marks) summarising it for the user. ",
    "Mention the location. Use 'degrees' rather than '°C'. Round numbers to whole values."
);

/// Soft upper bound on Gemma prose generation. Open-meteo already has a
/// 3-second hard timeout inside WeatherClient; if Gemma is slower than
/// this we fall back to the deterministic template.
const GEMMA_PROSE_TIMEOUT: Duration = Duration::from_secs(4);

struct WeatherPattern {
    regex: Regex,
    horizon: HorizonResolver,
}

enum HorizonResolver {
    Fixed(Horizon),
    /// Reads a named capture group ("h") and maps "today"/"tomorrow"/
    /// "this week" to the corresponding `Horizon`. Missing capture →
    /// `Horizon::Today`.
    FromCapture,
}

static WEATHER_PATTERNS: LazyLock<Vec<WeatherPattern>> = LazyLock::new(|| {
    let mk = |re: &str, horizon: HorizonResolver| WeatherPattern {
        regex: Regex::new(re).unwrap(),
        horizon,
    };
    vec![
        // Order matters within the skill: more-specific phrases first so
        // the bare "what's the weather" form doesn't shadow tomorrow/this-week.
        mk(
            r"^(?:what'?s the )?weather(?: like)? tomorrow$",
            HorizonResolver::Fixed(Horizon::Tomorrow),
        ),
        mk(
            r"^(?:what'?s the )?weather(?: like)? (?:this week|for the week)$",
            HorizonResolver::Fixed(Horizon::ThisWeek),
        ),
        mk(
            r"^(?:what'?s the )?weather(?: like)?(?: (?:today|right now|now))?$",
            HorizonResolver::Fixed(Horizon::Today),
        ),
        mk(
            r"^is it going to rain tomorrow$",
            HorizonResolver::Fixed(Horizon::Tomorrow),
        ),
        mk(
            r"^is it going to rain(?: today)?$",
            HorizonResolver::Fixed(Horizon::Today),
        ),
        mk(
            r"^how warm is it(?: today)?$",
            HorizonResolver::Fixed(Horizon::Today),
        ),
        mk(
            r"^what'?s the forecast(?:\s+for)?(?:\s+(?P<h>today|tomorrow|this week))?$",
            HorizonResolver::FromCapture,
        ),
    ]
});

pub struct WeatherSkill {
    weather: Arc<WeatherClient>,
    preferences: Arc<Preferences>,
    voice_config: Arc<VoiceConfig>,
}

impl WeatherSkill {
    pub fn new(
        weather: Arc<WeatherClient>,
        preferences: Arc<Preferences>,
        voice_config: Arc<VoiceConfig>,
    ) -> Self {
        Self {
            weather,
            preferences,
            voice_config,
        }
    }

    fn match_horizon(utt: &Utterance) -> Option<Horizon> {
        let text = utt.text.trim();
        if text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(text);
        for entry in WEATHER_PATTERNS.iter() {
            if let Some(caps) = entry.regex.captures(&normalised) {
                let h = match entry.horizon {
                    HorizonResolver::Fixed(h) => h,
                    HorizonResolver::FromCapture => match caps.name("h").map(|m| m.as_str()) {
                        Some("tomorrow") => Horizon::Tomorrow,
                        Some("this week") => Horizon::ThisWeek,
                        _ => Horizon::Today,
                    },
                };
                return Some(h);
            }
        }
        None
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for WeatherSkill {
    fn id(&self) -> &'static str {
        "weather"
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let horizon = Self::match_horizon(utt)?;
        let loc = &self.preferences.weather.location;

        let forecast_res = self
            .weather
            .fetch(loc.lat, loc.lon, horizon, &loc.name)
            .await;
        let forecast = match forecast_res {
            Ok(f) => f,
            Err(e) => {
                warn!(err = %e, horizon = horizon.as_str(), location = %loc.name,
                      "weather: open-meteo fetch failed");
                let prose = error_template(&loc.name);
                let _ = dispatch_confirmation(&ctx.state, &prose).await;
                return Some(Ok(weather_outcome(
                    horizon,
                    &loc.name,
                    json!({
                        "command": "weather_query",
                        "state": "fetch_failed",
                        "error": e.to_string(),
                    }),
                )));
            }
        };

        // Build a compact JSON the model can summarise. Mirrors the
        // structure of `Forecast` but tightens to just what's spoken.
        let model_input = forecast_summary_json(&forecast);

        let prose = match tokio::time::timeout(
            GEMMA_PROSE_TIMEOUT,
            ollama::chat_text(
                WEATHER_PROSE_SYSTEM,
                &model_input.to_string(),
                &self.voice_config,
            ),
        )
        .await
        {
            Ok(Ok(text)) => text,
            Ok(Err(e)) => {
                warn!(err = %e, horizon = horizon.as_str(),
                      "weather: Gemma prose call failed, using template");
                template_summary(&forecast)
            }
            Err(_) => {
                warn!(horizon = horizon.as_str(),
                      "weather: Gemma prose call timed out, using template");
                template_summary(&forecast)
            }
        };

        let _ = dispatch_confirmation(&ctx.state, &prose).await;

        Some(Ok(weather_outcome(
            horizon,
            &loc.name,
            json!({
                "command": "weather_query",
                "state": "ok",
                "horizon": horizon.as_str(),
                "location": loc.name,
                "spoken": prose,
                "forecast": forecast,
            }),
        )))
    }
}

fn weather_outcome(horizon: Horizon, location: &str, result: serde_json::Value) -> SkillOutcome {
    SkillOutcome {
        via: IntentVia::Regex,
        tool: Some("weather_query".to_string()),
        result,
        // Already spoken via dispatch_confirmation — the router must not
        // double-speak.
        confirmation: None,
        activation_args: json!({
            "horizon": horizon.as_str(),
            "location": location,
        }),
        should_unpause_after: true,
    }
}

fn forecast_summary_json(f: &Forecast) -> serde_json::Value {
    json!({
        "location": f.location_name,
        "horizon": f.horizon,
        "days": f.days,
    })
}

/// Deterministic English template used when Gemma is unavailable. Should
/// sound acceptable spoken aloud even if it's a bit clipped.
fn template_summary(f: &Forecast) -> String {
    let loc = &f.location_name;
    match f.horizon {
        "today" => {
            let d = &f.days[0];
            format!(
                "In {loc} today, the high is {hi} degrees, low {lo}, with {desc}.",
                hi = d.temp_max_c.round() as i32,
                lo = d.temp_min_c.round() as i32,
                desc = describe_weather(d.weather_code, d.precipitation_mm),
            )
        }
        "tomorrow" => {
            let d = &f.days[0];
            format!(
                "In {loc} tomorrow, the high is {hi} degrees, low {lo}, with {desc}.",
                hi = d.temp_max_c.round() as i32,
                lo = d.temp_min_c.round() as i32,
                desc = describe_weather(d.weather_code, d.precipitation_mm),
            )
        }
        _ => {
            let max_high = f
                .days
                .iter()
                .map(|d| d.temp_max_c)
                .fold(f64::MIN, f64::max);
            let min_low = f
                .days
                .iter()
                .map(|d| d.temp_min_c)
                .fold(f64::MAX, f64::min);
            let any_rain = f.days.iter().any(|d| d.precipitation_mm >= 1.0);
            let rain_clause = if any_rain {
                "with rain on some days"
            } else {
                "mostly dry"
            };
            format!(
                "In {loc} this week, highs around {hi} degrees, lows around {lo}, {rain_clause}.",
                hi = max_high.round() as i32,
                lo = min_low.round() as i32,
            )
        }
    }
}

fn error_template(loc: &str) -> String {
    format!("I couldn't reach the weather service for {loc} just now.")
}

/// Map an open-meteo WMO weather code + precipitation to a short English
/// phrase. Coarse on purpose — the LLM gets the raw code anyway.
fn describe_weather(code: u32, precip_mm: f64) -> String {
    let base = match code {
        0 => "clear skies",
        1 | 2 => "mostly sunny",
        3 => "cloudy",
        45 | 48 => "fog",
        51 | 53 | 55 => "light drizzle",
        56 | 57 => "freezing drizzle",
        61 | 63 | 65 => "rain",
        66 | 67 => "freezing rain",
        71 | 73 | 75 => "snow",
        77 => "snow grains",
        80 | 81 | 82 => "rain showers",
        85 | 86 => "snow showers",
        95 => "thunderstorms",
        96 | 99 => "thunderstorms with hail",
        _ => "mixed weather",
    }
    .to_string();
    if precip_mm >= 5.0 && !base.contains("rain") && !base.contains("snow") {
        format!("{base}, heavy precipitation")
    } else {
        base
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather_client::DayForecast;

    fn assert_horizon(text: &str, expected: Horizon) {
        let got = WeatherSkill::match_horizon(&Utterance::text(text))
            .unwrap_or_else(|| panic!("expected match for: {text:?}"));
        assert_eq!(got, expected, "wrong horizon for {text:?}");
    }

    #[test]
    fn matches_today_phrasings() {
        for t in [
            "what's the weather like today",
            "what's the weather like",
            "what's the weather",
            "weather today",
            "weather",
            "weather right now",
            "weather now",
            "is it going to rain",
            "is it going to rain today",
            "how warm is it",
            "how warm is it today",
            "what's the forecast",
            "what's the forecast today",
            "what's the forecast for today",
        ] {
            assert_horizon(t, Horizon::Today);
        }
    }

    #[test]
    fn matches_tomorrow_phrasings() {
        for t in [
            "what's the weather like tomorrow",
            "what's the weather tomorrow",
            "weather tomorrow",
            "is it going to rain tomorrow",
            "what's the forecast tomorrow",
            "what's the forecast for tomorrow",
        ] {
            assert_horizon(t, Horizon::Tomorrow);
        }
    }

    #[test]
    fn matches_this_week_phrasings() {
        for t in [
            "what's the weather like this week",
            "what's the weather this week",
            "weather this week",
            "weather for the week",
            "what's the forecast this week",
            "what's the forecast for this week",
        ] {
            assert_horizon(t, Horizon::ThisWeek);
        }
    }

    #[test]
    fn rejects_non_weather() {
        for t in [
            "play radio 4",
            "stop everything",
            "set a five minute timer",
            "add bread to the shopping list",
            "what's playing",
            "pause",
        ] {
            assert!(
                WeatherSkill::match_horizon(&Utterance::text(t)).is_none(),
                "should not match: {t:?}"
            );
        }
    }

    #[test]
    fn rejects_empty() {
        assert!(WeatherSkill::match_horizon(&Utterance::text("")).is_none());
        assert!(WeatherSkill::match_horizon(&Utterance::text("   ")).is_none());
    }

    fn day(date: &str, hi: f64, lo: f64, precip: f64, code: u32) -> DayForecast {
        DayForecast {
            date: date.to_string(),
            temp_max_c: hi,
            temp_min_c: lo,
            precipitation_mm: precip,
            weather_code: code,
        }
    }

    #[test]
    fn today_template_summarises_one_day() {
        let f = Forecast {
            horizon: "today",
            location_name: "Zürich".to_string(),
            days: vec![day("2026-05-12", 18.4, 9.1, 0.0, 1)],
        };
        let prose = template_summary(&f);
        assert!(prose.contains("Zürich"));
        assert!(prose.contains("today"));
        assert!(prose.contains("18"));
        assert!(prose.contains("9"));
        assert!(prose.contains("mostly sunny"));
    }

    #[test]
    fn this_week_template_summarises_range() {
        let f = Forecast {
            horizon: "this_week",
            location_name: "Zürich".to_string(),
            days: vec![
                day("2026-05-12", 18.4, 9.1, 0.0, 1),
                day("2026-05-13", 19.2, 10.3, 1.2, 80),
                day("2026-05-14", 16.0, 8.7, 4.5, 61),
            ],
        };
        let prose = template_summary(&f);
        assert!(prose.contains("Zürich"));
        assert!(prose.contains("this week"));
        assert!(prose.contains("rain on some days"));
    }

    #[test]
    fn this_week_template_says_mostly_dry_when_no_rain() {
        let f = Forecast {
            horizon: "this_week",
            location_name: "Zürich".to_string(),
            days: vec![
                day("2026-05-12", 18.4, 9.1, 0.0, 1),
                day("2026-05-13", 19.2, 10.3, 0.2, 2),
            ],
        };
        let prose = template_summary(&f);
        assert!(prose.contains("mostly dry"));
    }

    #[test]
    fn describe_weather_covers_common_codes() {
        assert_eq!(describe_weather(0, 0.0), "clear skies");
        assert_eq!(describe_weather(1, 0.0), "mostly sunny");
        assert_eq!(describe_weather(3, 0.0), "cloudy");
        assert_eq!(describe_weather(45, 0.0), "fog");
        assert_eq!(describe_weather(61, 0.5), "rain");
        assert_eq!(describe_weather(80, 0.0), "rain showers");
        assert_eq!(describe_weather(95, 0.0), "thunderstorms");
        assert_eq!(describe_weather(7777, 0.0), "mixed weather");
    }

    mod integration {
        use super::*;
        use crate::config::{AsrFallback, Config};
        use crate::preferences::{Location, WeatherPrefs};
        use crate::server::ServerState;
        use axum::{routing::get, routing::post, Json, Router};
        use serde_json::{json, Value};
        use std::sync::Arc;

        async fn spawn(router: Router) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            format!("http://{}", addr)
        }

        async fn spawn_open_meteo() -> String {
            let router = Router::new().route(
                "/v1/forecast",
                get(|| async {
                    Json(json!({
                        "daily": {
                            "time": ["2026-05-12"],
                            "temperature_2m_max": [18.4],
                            "temperature_2m_min": [9.1],
                            "precipitation_sum": [0.0],
                            "weather_code": [1]
                        }
                    }))
                }),
            );
            spawn(router).await
        }

        async fn spawn_ollama_with_reply(text: &'static str) -> String {
            let router = Router::new().route(
                "/v1/chat/completions",
                post(move |Json(_): Json<Value>| async move {
                    Json(json!({
                        "choices": [{
                            "message": { "role": "assistant", "content": text }
                        }]
                    }))
                }),
            );
            spawn(router).await
        }

        async fn spawn_ollama_500() -> String {
            let router = Router::new().route(
                "/v1/chat/completions",
                post(|| async {
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "boom",
                    )
                }),
            );
            spawn(router).await
        }

        fn test_cfg() -> Config {
            Config {
                http_listen: "127.0.0.1:0".to_string(),
                resolver_url: "http://127.0.0.1:9".to_string(),
                socks_proxy: None,
                vm_ssh: None,
                dry_run: true,
                tts_url: "http://127.0.0.1:9".to_string(),
                tts_enabled: false,
                tts_timeout_secs: 1,
                whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
                shopping_list_group_jid: String::new(),
                timer_state_path: std::env::temp_dir()
                    .join(format!("rb-weather-timer-{}.json", uuid::Uuid::new_v4())),
                satellite_url: "http://127.0.0.1:9".to_string(),
                chime_file: "timer-fire.wav".to_string(),
                timers_enabled: false,
                asr_enabled: false,
                asr_url: "http://127.0.0.1:9".to_string(),
                asr_timeout_ms: 100,
                asr_fallback: AsrFallback::GemmaAudio,
                activations_enabled: false,
                activations_dir: std::env::temp_dir()
                    .join(format!("rb-weather-act-{}", uuid::Uuid::new_v4())),
                activations_cap: 10,
                activations_max_wav_bytes: 1024,
                wake_phrase_strip_regex: String::new(),
                preferences_path: std::env::temp_dir()
                    .join(format!("rb-weather-prefs-{}.json", uuid::Uuid::new_v4())),
            }
        }

        fn zurich_prefs() -> Arc<Preferences> {
            Arc::new(Preferences {
                version: 1,
                weather: WeatherPrefs {
                    location: Location {
                        name: "Zürich".to_string(),
                        lat: 47.3769,
                        lon: 8.5417,
                    },
                },
            })
        }

        fn voice_cfg(ollama_url: String) -> Arc<VoiceConfig> {
            Arc::new(VoiceConfig {
                ollama_base_url: ollama_url,
                model: "gemma4:e4b".to_string(),
                keep_alive: "24h".to_string(),
                request_timeout_secs: 5,
            })
        }

        #[tokio::test]
        async fn dispatch_speaks_gemma_prose_on_success() {
            let weather_url = spawn_open_meteo().await;
            let ollama_url =
                spawn_ollama_with_reply("In Zürich today, mostly sunny with a high of 18.").await;

            let skill = WeatherSkill::new(
                Arc::new(WeatherClient::with_base_url(weather_url).unwrap()),
                zurich_prefs(),
                voice_cfg(ollama_url),
            );
            let ctx = OrchestratorContext::new(ServerState::new(test_cfg()).unwrap());

            let outcome = skill
                .try_dispatch(&ctx, &Utterance::text("what's the weather like today"))
                .await
                .expect("claimed")
                .expect("ok");
            assert_eq!(outcome.tool.as_deref(), Some("weather_query"));
            assert!(outcome.confirmation.is_none(), "skill speaks directly");
            assert_eq!(outcome.result["state"], "ok");
            assert_eq!(outcome.result["horizon"], "today");
            assert_eq!(outcome.result["location"], "Zürich");
            assert_eq!(
                outcome.result["spoken"],
                "In Zürich today, mostly sunny with a high of 18."
            );
            assert_eq!(outcome.activation_args["horizon"], "today");
            assert_eq!(outcome.activation_args["location"], "Zürich");
        }

        #[tokio::test]
        async fn dispatch_falls_back_to_template_when_gemma_errors() {
            let weather_url = spawn_open_meteo().await;
            let ollama_url = spawn_ollama_500().await;

            let skill = WeatherSkill::new(
                Arc::new(WeatherClient::with_base_url(weather_url).unwrap()),
                zurich_prefs(),
                voice_cfg(ollama_url),
            );
            let ctx = OrchestratorContext::new(ServerState::new(test_cfg()).unwrap());

            let outcome = skill
                .try_dispatch(&ctx, &Utterance::text("weather today"))
                .await
                .expect("claimed")
                .expect("ok");
            let spoken = outcome.result["spoken"].as_str().unwrap();
            assert!(spoken.contains("Zürich"), "spoken: {spoken}");
            assert!(spoken.contains("today"), "spoken: {spoken}");
            assert!(
                spoken.contains("18") && spoken.contains("9"),
                "expected template numbers; got: {spoken}"
            );
        }

        #[tokio::test]
        async fn dispatch_reports_fetch_failure_without_panicking() {
            // open-meteo URL points at a dead port → fetch fails fast.
            let skill = WeatherSkill::new(
                Arc::new(
                    WeatherClient::with_base_url("http://127.0.0.1:1".to_string()).unwrap(),
                ),
                zurich_prefs(),
                voice_cfg("http://127.0.0.1:1".to_string()),
            );
            let ctx = OrchestratorContext::new(ServerState::new(test_cfg()).unwrap());

            let outcome = skill
                .try_dispatch(&ctx, &Utterance::text("weather today"))
                .await
                .expect("claimed")
                .expect("ok");
            assert_eq!(outcome.result["state"], "fetch_failed");
        }

        #[tokio::test]
        async fn dispatch_returns_none_for_non_weather_utterance() {
            let skill = WeatherSkill::new(
                Arc::new(WeatherClient::new().unwrap()),
                zurich_prefs(),
                voice_cfg("http://127.0.0.1:1".to_string()),
            );
            let ctx = OrchestratorContext::new(ServerState::new(test_cfg()).unwrap());

            let result = skill
                .try_dispatch(&ctx, &Utterance::text("play radio 4"))
                .await;
            assert!(result.is_none(), "weather skill must not claim non-weather");
        }
    }
}
