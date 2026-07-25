//! Prose-payload plumbing for the weather skill: the local-clock read,
//! the late-evening horizon fall-through, and the per-horizon JSON payload
//! handed to Gemma alongside the matching prose prompt.

use serde_json::{json, Value};

use crate::weather_client::{Forecast, Horizon, HourlyForecast};

/// Returns the orchestrator's current local hour and minute. Test override
/// via `RADIOBOX_WEATHER_NOW_HHMM=<HH>:<MM>` (e.g. `23:45`) — used by
/// §6.6 to exercise the late-evening fall-through. Production uses
/// `chrono::Local::now()`; the kitchen Pi and Mac Studio both run
/// Europe/Zurich (`project_deployment_single_household`), so the local
/// hour matches open-meteo's `timezone=auto` view.
pub(super) fn current_local_hour_minute() -> (u32, u32) {
    // Tests pin the clock per-thread, NOT via the env var: each
    // `#[tokio::test]` runs its dispatch on its own thread, so a
    // thread-local can't leak into concurrently-running tests. The env
    // override below is process-global and read at dispatch time — when the
    // §6.6 test used it, any other weather test with a dispatch in flight
    // saw 23:45, triggered its own tomorrow refetch, and flaked its
    // open-meteo call-count assertion.
    #[cfg(test)]
    if let Some((h, m)) = tests_now_hhmm::get() {
        return (h, m);
    }
    if let Ok(stub) = std::env::var("RADIOBOX_WEATHER_NOW_HHMM") {
        if let Some((h, m)) = stub.split_once(':') {
            if let (Ok(h), Ok(m)) = (h.parse::<u32>(), m.parse::<u32>()) {
                return (h, m);
            }
        }
    }
    // Unit tests that don't pin the clock get a deterministic midday so a
    // "today" query always has remaining hourly slots — otherwise their
    // open-meteo call-count assertions flake after the local late-evening
    // fall-through cutoff. Tests that DO exercise the fall-through set
    // `RADIOBOX_WEATHER_NOW_HHMM` explicitly (handled above).
    #[cfg(test)]
    {
        return (12, 0);
    }
    #[cfg(not(test))]
    {
        use chrono::Timelike;
        let now = chrono::Local::now();
        (now.hour(), now.minute())
    }
}

/// Per-thread clock override for tests (see `current_local_hour_minute`).
#[cfg(test)]
pub(super) mod tests_now_hhmm {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
    }

    pub(crate) fn get() -> Option<(u32, u32)> {
        NOW.with(|c| c.get())
    }

    pub(crate) fn set(h: u32, m: u32) {
        NOW.with(|c| c.set(Some((h, m))));
    }

    pub(crate) fn clear() {
        NOW.with(|c| c.set(None));
    }
}

/// Pick the horizon to *serve* given what the user requested. When the
/// requested horizon is `Today` and the from-now hourly slice would be
/// empty (the current local hour is at or past the last hourly entry),
/// fall through to `Tomorrow`. Otherwise return the requested horizon.
pub(super) fn pick_served_horizon(
    requested: Horizon,
    forecast: &Forecast,
    hour: u32,
    minute: u32,
) -> Horizon {
    if requested != Horizon::Today {
        return requested;
    }
    let Some(hourly) = forecast.hourly.as_ref() else {
        return requested;
    };
    if from_now_slice_indices(hourly, hour, minute).is_empty() {
        Horizon::Tomorrow
    } else {
        Horizon::Today
    }
}

/// Indices into `hourly.time` whose hour is at or after the next slot
/// boundary from `(hour, minute)`. The current ongoing hour is skipped
/// once minute > 0 — its forecast represents conditions that have
/// already started, so a "from now" narrative reads better starting at
/// the next top-of-hour. At 14:00 returns indices for hours 14..=23; at
/// 14:30 returns 15..=23; at 23:45 returns an empty vector.
fn from_now_slice_indices(hourly: &HourlyForecast, hour: u32, minute: u32) -> Vec<usize> {
    let start_hour = if minute == 0 {
        hour
    } else {
        hour.saturating_add(1)
    };
    hourly
        .time
        .iter()
        .enumerate()
        .filter_map(|(i, t)| iso_hour(t).filter(|h| *h >= start_hour).map(|_| i))
        .collect()
}

/// Parse the hour component out of an ISO timestamp like
/// `"2026-05-12T15:00"`. Returns `None` on malformed input.
fn iso_hour(ts: &str) -> Option<u32> {
    ts.get(11..13).and_then(|h| h.parse::<u32>().ok())
}

/// Slice an hourly block to the indices returned by
/// `from_now_slice_indices`. Used by `build_prose_user_content` for the
/// Today horizon.
fn slice_hourly(h: &HourlyForecast, indices: &[usize]) -> HourlyForecast {
    HourlyForecast {
        time: indices.iter().map(|&i| h.time[i].clone()).collect(),
        temperature_2m: indices.iter().map(|&i| h.temperature_2m[i]).collect(),
        precipitation: indices.iter().map(|&i| h.precipitation[i]).collect(),
        weather_code: indices.iter().map(|&i| h.weather_code[i]).collect(),
        apparent_temperature: indices.iter().map(|&i| h.apparent_temperature[i]).collect(),
    }
}

/// Build the per-horizon user-content payload passed to Gemma alongside
/// the corresponding system prompt. The Today payload carries
/// `current_weather` + a from-now hourly slice; Tomorrow carries
/// tomorrow's 24-hour slice; ThisWeek carries only the 5-day daily
/// aggregates.
pub(super) fn build_prose_user_content(
    forecast: &Forecast,
    served_horizon: Horizon,
    hour: u32,
    minute: u32,
) -> Value {
    match served_horizon {
        Horizon::Today => {
            let from_now = forecast
                .hourly
                .as_ref()
                .map(|h| slice_hourly(h, &from_now_slice_indices(h, hour, minute)));
            json!({
                "location": forecast.location_name,
                "horizon": "today",
                "current_local_time": format!("{:02}:{:02}", hour, minute),
                "current_weather": forecast.current,
                "hourly_from_now": from_now,
                "today": forecast.days.first(),
            })
        }
        Horizon::Tomorrow => {
            // Tomorrow's date comes from days[0] (after the client has
            // dropped today). Weekday label is best-effort: the date
            // string is "YYYY-MM-DD"; if it parses, use chrono to map.
            let tomorrow_day = forecast.days.first();
            let weekday = tomorrow_day
                .and_then(|d| chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok())
                .map(|d| d.format("%A").to_string());
            json!({
                "location": forecast.location_name,
                "horizon": "tomorrow",
                "weekday": weekday,
                "tomorrow": tomorrow_day,
                "hourly": forecast.hourly,
            })
        }
        Horizon::ThisWeek => {
            let day0_weekday = forecast
                .days
                .first()
                .and_then(|d| chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok())
                .map(|d| d.format("%A").to_string());
            json!({
                "location": forecast.location_name,
                "horizon": "this_week",
                "day0_weekday": day0_weekday,
                "days": forecast.days,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_common::{
        forecast_today_with_hourly, forecast_tomorrow_with_hourly, forecast_week, hourly_24,
    };
    use super::*;

    /// §6.5 — Today: the user-content payload carries `current_weather`,
    /// a from-now hourly slice, and the day-0 daily entry. The system
    /// prompt for `Horizon::Today` is `WEATHER_PROSE_SYSTEM_TODAY`.
    #[test]
    fn user_content_today_has_current_weather_and_from_now_slice() {
        let f = forecast_today_with_hourly();
        let content = build_prose_user_content(&f, Horizon::Today, 15, 0);
        assert_eq!(content["location"], "Zürich");
        assert_eq!(content["horizon"], "today");
        assert_eq!(content["current_local_time"], "15:00");
        assert!(
            !content["current_weather"].is_null(),
            "Today payload must carry current_weather"
        );
        let slice = content["hourly_from_now"]
            .as_object()
            .expect("hourly_from_now object");
        let times = slice["time"].as_array().expect("time array");
        assert_eq!(
            times.len(),
            9,
            "from-now slice at 15:00 must include hours 15..=23 (9 entries); got {times:?}"
        );
        assert!(times.iter().all(|t| {
            let s = t.as_str().unwrap();
            iso_hour(s).unwrap() >= 15
        }));
    }

    /// §6.5 — Tomorrow: the user-content payload carries the
    /// 24-hour hourly array and a weekday label, NOT current_weather.
    #[test]
    fn user_content_tomorrow_has_24h_hourly_and_no_current_weather() {
        let f = forecast_tomorrow_with_hourly();
        let content = build_prose_user_content(&f, Horizon::Tomorrow, 15, 0);
        assert_eq!(content["location"], "Zürich");
        assert_eq!(content["horizon"], "tomorrow");
        assert!(
            content.get("current_weather").is_none(),
            "Tomorrow payload must NOT include a top-level current_weather field"
        );
        let times = content["hourly"]["time"]
            .as_array()
            .expect("hourly.time array");
        assert_eq!(times.len(), 24);
        // 2026-05-13 was a Wednesday (sanity check: depends only on the
        // date arithmetic, no system-time dependency).
        assert_eq!(content["weekday"], "Wednesday");
    }

    /// §6.5 — ThisWeek: payload carries the 5-day daily array only;
    /// no hourly, no current_weather.
    #[test]
    fn user_content_this_week_has_only_daily() {
        let f = forecast_week();
        let content = build_prose_user_content(&f, Horizon::ThisWeek, 15, 0);
        assert_eq!(content["location"], "Zürich");
        assert_eq!(content["horizon"], "this_week");
        assert!(content.get("hourly").is_none());
        assert!(content.get("current_weather").is_none());
        let days = content["days"].as_array().expect("days array");
        assert_eq!(days.len(), 5);
    }

    /// §6.6: late-evening fall-through. At 23:45 the from-now slice is
    /// empty, so `pick_served_horizon` swaps `Today` → `Tomorrow`.
    #[test]
    fn pick_served_horizon_late_evening_falls_through_to_tomorrow() {
        let f = forecast_today_with_hourly();
        assert_eq!(
            pick_served_horizon(Horizon::Today, &f, 23, 45),
            Horizon::Tomorrow,
            "Today asked at 23:45 must fall through to Tomorrow"
        );
        assert_eq!(
            pick_served_horizon(Horizon::Today, &f, 15, 0),
            Horizon::Today,
            "Today asked at 15:00 stays Today"
        );
        // Tomorrow/ThisWeek are never overridden by the fall-through.
        assert_eq!(
            pick_served_horizon(Horizon::Tomorrow, &f, 23, 45),
            Horizon::Tomorrow
        );
    }

    /// Sanity check on the from-now slicing rules used by the late-evening
    /// fall-through and the Today user-content payload.
    #[test]
    fn from_now_slice_skips_current_minute_past_top_of_hour() {
        let h = hourly_24("2026-05-12");
        assert_eq!(from_now_slice_indices(&h, 14, 0).len(), 10); // 14..=23
        assert_eq!(from_now_slice_indices(&h, 14, 30).len(), 9); // 15..=23
        assert_eq!(from_now_slice_indices(&h, 23, 0).len(), 1); // [23]
        assert!(from_now_slice_indices(&h, 23, 45).is_empty()); // fall-through
    }
}
