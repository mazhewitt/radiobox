//! Weather dispatch — composes a short spoken forecast from open-meteo's
//! structured response (MeteoSwiss ICON-CH model), via Gemma prose.
//!
//! Weather is a Gemma-routed tool (no closed-vocab regex). Gemma picks
//! `weather_query(horizon)` from the supported tool schema; the LLM-
//! fallthrough dispatcher then calls [`dispatch_weather`] with the parsed
//! horizon. This module just performs the open-meteo fetch + prose
//! composition + speak.
//!
//! Failures (open-meteo timeout, Gemma error, empty response) fall back
//! to a deterministic English template so the user always hears
//! something. The speech path reuses `dispatch_confirmation` (the same
//! seam ShoppingListSkill uses for variable-length text).
//!
//! Default location lives in [`crate::preferences::Preferences`]
//! (a JSON file at `$RADIOBOX_PREFERENCES_PATH`, Küsnacht by default).

use std::time::Duration;

use async_trait::async_trait;
use radiobox_common::skill_prompts::{weather_tools, WEATHER_PROMPT_FRAGMENT};
use radiobox_voice::ollama;
use radiobox_voice::skill::{IntentVia, Skill, SkillFailure, SkillOutcome, Utterance};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use serde_json::{json, Value};
use tracing::warn;

use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::weather_client::{Forecast, Horizon};

/// Weather is LLM-routed only — there is no closed-vocab regex path. This
/// skill exists so the LLM aggregator can collect its prompt fragment +
/// tool schema; `try_dispatch` always returns `None` and the LLM
/// fallthrough picks up the utterance and dispatches via
/// [`dispatch_weather`].
pub struct WeatherSkill;

impl WeatherSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WeatherSkill {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for WeatherSkill {
    fn id(&self) -> &'static str {
        "weather"
    }

    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(WEATHER_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        weather_tools()
    }
}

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

/// Parse the wire-format horizon string Gemma emits into the typed
/// [`Horizon`] used by `WeatherClient`. Defaults to `Today` on any
/// unrecognised value — defensive, but the voice tool schema's `enum`
/// already constrains the input.
fn parse_horizon(s: &str) -> Horizon {
    match s {
        "tomorrow" => Horizon::Tomorrow,
        "this_week" => Horizon::ThisWeek,
        _ => Horizon::Today,
    }
}

pub(super) async fn dispatch_weather(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let horizon_str = match &resolved.playable {
        ResolvedPlayable::WeatherQuery { horizon } => horizon.as_str(),
        _ => unreachable!("dispatch_weather called with non-WeatherQuery variant"),
    };
    let horizon = parse_horizon(horizon_str);
    let loc = &ctx.state.preferences.weather.location;

    let forecast_res = ctx
        .state
        .weather_client
        .fetch(loc.lat, loc.lon, horizon, &loc.name)
        .await;
    let forecast = match forecast_res {
        Ok(f) => f,
        Err(e) => {
            warn!(err = %e, horizon = horizon.as_str(), location = %loc.name,
                  "weather: open-meteo fetch failed");
            let prose = error_template(&loc.name);
            let _ = dispatch_confirmation(&ctx.state, &prose).await;
            return Ok(weather_outcome(
                via,
                horizon,
                &loc.name,
                json!({
                    "command": "weather_query",
                    "state": "fetch_failed",
                    "error": e.to_string(),
                    "spoken": prose,
                }),
            ));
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
            &ctx.state.voice_config,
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

    Ok(weather_outcome(
        via,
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
    ))
}

fn weather_outcome(
    via: IntentVia,
    horizon: Horizon,
    location: &str,
    result: serde_json::Value,
) -> SkillOutcome {
    SkillOutcome {
        via,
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
        attributed_skill: Some("weather"),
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

    #[test]
    fn parse_horizon_maps_wire_values() {
        assert_eq!(parse_horizon("today"), Horizon::Today);
        assert_eq!(parse_horizon("tomorrow"), Horizon::Tomorrow);
        assert_eq!(parse_horizon("this_week"), Horizon::ThisWeek);
        // Defensive default — voice schema enum constrains the input, but
        // an unrecognised value must not panic.
        assert_eq!(parse_horizon("next_year"), Horizon::Today);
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

}
