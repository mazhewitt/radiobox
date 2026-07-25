//! Shared `Forecast` fixtures for the weather skill's unit tests. Moved
//! here verbatim from the single-file skill's `mod tests` so both the
//! formatting tests (`format.rs`) and the prose-payload tests
//! (`payload.rs`) can build the same shapes.

use crate::weather_client::{CurrentWeather, DayForecast, Forecast, HourlyForecast};

pub(super) fn day(date: &str, hi: f64, lo: f64, precip: f64, code: u32) -> DayForecast {
    DayForecast {
        date: date.to_string(),
        temp_max_c: hi,
        temp_min_c: lo,
        precipitation_mm: precip,
        weather_code: code,
    }
}

pub(super) fn hourly_24(date: &str) -> HourlyForecast {
    HourlyForecast {
        time: (0..24).map(|h| format!("{date}T{h:02}:00")).collect(),
        temperature_2m: vec![12.0; 24],
        precipitation: vec![0.0; 24],
        weather_code: vec![1u32; 24],
        apparent_temperature: vec![11.0; 24],
    }
}

pub(super) fn forecast_today_with_hourly() -> Forecast {
    Forecast {
        horizon: "today",
        location_name: "Zürich".to_string(),
        days: vec![day("2026-05-12", 18.4, 9.1, 0.0, 1)],
        current: Some(CurrentWeather {
            time: "2026-05-12T15:00".to_string(),
            temperature: 16.4,
            weathercode: 2,
        }),
        hourly: Some(hourly_24("2026-05-12")),
    }
}

pub(super) fn forecast_tomorrow_with_hourly() -> Forecast {
    Forecast {
        horizon: "tomorrow",
        location_name: "Zürich".to_string(),
        days: vec![day("2026-05-13", 19.2, 10.3, 1.2, 80)],
        current: Some(CurrentWeather {
            time: "2026-05-12T15:00".to_string(),
            temperature: 16.4,
            weathercode: 2,
        }),
        hourly: Some(hourly_24("2026-05-13")),
    }
}

pub(super) fn forecast_week() -> Forecast {
    Forecast {
        horizon: "this_week",
        location_name: "Zürich".to_string(),
        days: vec![
            day("2026-05-12", 18.4, 9.1, 0.0, 1),
            day("2026-05-13", 19.2, 10.3, 1.2, 80),
            day("2026-05-14", 16.0, 8.7, 4.5, 61),
            day("2026-05-15", 14.4, 7.2, 6.7, 63),
            day("2026-05-16", 17.1, 9.8, 0.3, 2),
        ],
        current: None,
        hourly: None,
    }
}
