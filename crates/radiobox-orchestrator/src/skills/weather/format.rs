//! Deterministic spoken-text formatting for the weather skill: the
//! template fallbacks used when Gemma prose is unavailable, plus the WMO
//! weather-code phrasebook they share.

use crate::weather_client::Forecast;

/// Deterministic English template used when Gemma is unavailable. Should
/// sound acceptable spoken aloud even if it's a bit clipped.
pub(super) fn template_summary(f: &Forecast) -> String {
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
            // §7.1 / spec: Tomorrow arm produces
            // "Tomorrow in <location>, the high is <hi> degrees, low <lo>, with <description>."
            let d = &f.days[0];
            format!(
                "Tomorrow in {loc}, the high is {hi} degrees, low {lo}, with {desc}.",
                hi = d.temp_max_c.round() as i32,
                lo = d.temp_min_c.round() as i32,
                desc = describe_weather(d.weather_code, d.precipitation_mm),
            )
        }
        _ => {
            let max_high = f.days.iter().map(|d| d.temp_max_c).fold(f64::MIN, f64::max);
            let min_low = f.days.iter().map(|d| d.temp_min_c).fold(f64::MAX, f64::min);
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

pub(super) fn error_template(loc: &str) -> String {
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
    use super::super::tests_common::{day, forecast_today_with_hourly, forecast_week};
    use super::*;

    #[test]
    fn today_template_summarises_one_day() {
        let f = Forecast {
            horizon: "today",
            location_name: "Zürich".to_string(),
            days: vec![day("2026-05-12", 18.4, 9.1, 0.0, 1)],
            current: None,
            hourly: None,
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
            current: None,
            hourly: None,
        };
        let prose = template_summary(&f);
        assert!(prose.contains("Zürich"));
        assert!(prose.contains("this week"));
        assert!(prose.contains("rain on some days"));
    }

    /// §7.1 / spec scenario: the Tomorrow template arm produces the
    /// `"Tomorrow in <location>, the high is..."` shape (NOT the older
    /// `"In <location> tomorrow, ..."` form).
    #[test]
    fn tomorrow_template_uses_tomorrow_in_location_prefix() {
        let f = Forecast {
            horizon: "tomorrow",
            location_name: "Zürich".to_string(),
            days: vec![day("2026-05-13", 19.2, 10.3, 1.2, 80)],
            current: None,
            hourly: None,
        };
        let prose = template_summary(&f);
        assert!(
            prose.starts_with("Tomorrow in Zürich,"),
            "expected `Tomorrow in Zürich,` prefix; got: {prose}"
        );
        assert!(
            !prose.contains("In Zürich tomorrow"),
            "Tomorrow template must NOT use the older `In <loc> tomorrow` phrasing; got: {prose}"
        );
        assert!(prose.contains("the high is 19 degrees"));
        assert!(prose.contains("low 10"));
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
            current: None,
            hourly: None,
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

    /// §7.3: `template_summary` works for both shapes of `Forecast` —
    /// hourly/current present (Today/Tomorrow path) AND absent (ThisWeek
    /// path). The template ignores hourly/current in both cases.
    // spec: weather-forecast/template-ignores-hourly-and-current-weather
    #[test]
    fn template_summary_ignores_hourly_and_current() {
        let with_intraday = forecast_today_with_hourly();
        let no_intraday = Forecast {
            current: None,
            hourly: None,
            ..forecast_today_with_hourly()
        };
        assert_eq!(
            template_summary(&with_intraday),
            template_summary(&no_intraday),
            "template_summary must depend only on `days`, never on hourly/current"
        );

        // ThisWeek path — no hourly/current possible — must still render
        // a well-formed sentence.
        let prose = template_summary(&forecast_week());
        assert!(prose.contains("Zürich"));
        assert!(prose.contains("this week"));
    }
}
