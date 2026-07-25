//! Reply templates for the waste-collection skill: the per-intent
//! renderer, the yes/no and count-month shapes, and the `LoadError`
//! mapping that decides which failure prose the user hears.

use chrono::{Datelike, Duration, NaiveDate, Weekday};

use super::date_phrase::{
    capitalise, full_date_phrase, future_date_phrase, join_with_and, ordinal, weekday_name,
};
use super::intent::WasteIntent;
use super::next_any::render_next_any;
use crate::waste_schedule::{LoadError, Stream, StreamLoaderRegistry};

pub(super) fn no_schedule_prose(year: i32) -> String {
    format!("I don't have a waste calendar for {year}. The schedule needs updating.")
}

// ── Rendering ───────────────────────────────────────────────────────────

/// User-facing message when the Mr. Green API call fails. Per the
/// freshness-failure spec: never fall back to LLM guessing; this exact
/// phrasing is what the user hears.
pub(super) const MR_GREEN_NETWORK_PROSE: &str = "I can't reach Mr. Green right now.";

/// Render an intent against the per-stream loader registry. Each
/// branch handles its own `LoadError` mapping so the failure message
/// reflects the stream that actually failed.
pub(super) fn render_for_intent(
    intent: WasteIntent,
    today: NaiveDate,
    registry: &StreamLoaderRegistry,
) -> String {
    match intent {
        WasteIntent::Next(stream) => match registry.dates(stream, today) {
            Ok(dates) => render_next_date(stream, today, dates[0]),
            Err(err) => render_load_error(stream, err, today),
        },
        WasteIntent::NextAny => render_next_any(registry, today),
        WasteIntent::IsToday(stream) => match registry.dates(stream, today) {
            Ok(dates) if dates[0] == today => format!(
                "Yes, {label} collection is today, {weekday}.",
                label = stream.english(),
                weekday = weekday_name(today),
            ),
            Ok(dates) => format!(
                "No, {label} is next on {date_phrase}.",
                label = stream.english(),
                date_phrase = full_date_phrase(today, dates[0]),
            ),
            Err(err) => render_load_error(stream, err, today),
        },
        WasteIntent::IsTomorrow(stream) => {
            let tomorrow = today + Duration::days(1);
            match registry.dates(stream, today) {
                Ok(dates) if dates[0] == tomorrow => format!(
                    "Yes, {label} collection is tomorrow, {weekday} the {ordinal}.",
                    label = stream.english(),
                    weekday = weekday_name(tomorrow),
                    ordinal = ordinal(tomorrow.day()),
                ),
                Ok(dates) => format!(
                    "No, {label} is next on {date_phrase}.",
                    label = stream.english(),
                    date_phrase = full_date_phrase(today, dates[0]),
                ),
                Err(err) => render_load_error(stream, err, today),
            }
        }
        WasteIntent::IsOnWeekday(stream, weekday) => match registry.dates(stream, today) {
            Ok(dates) => render_is_on_weekday(stream, today, weekday, &dates),
            Err(err) => render_load_error(stream, err, today),
        },
        WasteIntent::CountInMonth(stream) => match registry.dates(stream, today) {
            Ok(dates) => render_count_month(stream, today, &dates),
            Err(err) => render_load_error(stream, err, today),
        },
    }
}

pub(super) fn render_is_on_weekday(
    stream: Stream,
    today: NaiveDate,
    weekday: Weekday,
    dates: &[NaiveDate],
) -> String {
    // First upcoming instance of the named weekday (today included).
    let mut day = today;
    let mut target: Option<NaiveDate> = None;
    for _ in 0..7 {
        if day.weekday() == weekday {
            target = Some(day);
            break;
        }
        day += Duration::days(1);
    }
    let target = target.expect("loop guarantees a target");
    let label = stream.english();
    let weekday_str = weekday_name(target);
    if dates.contains(&target) {
        format!(
            "Yes, {label} is on {weekday_str} the {ordinal}.",
            ordinal = ordinal(target.day()),
        )
    } else {
        // Name the actual next date for context.
        format!(
            "No, the next {label} date is {date_phrase}.",
            date_phrase = full_date_phrase(today, dates[0]),
        )
    }
}

pub(super) fn render_count_month(stream: Stream, today: NaiveDate, dates: &[NaiveDate]) -> String {
    let month = today.month();
    let year = today.year();
    let in_month: Vec<NaiveDate> = dates
        .iter()
        .copied()
        .filter(|d| d.month() == month && d.year() == year)
        .collect();
    let label = stream.english();
    match in_month.len() {
        0 => format!("There are no more {label} pickups this month.",),
        1 => format!(
            "There is 1 {label} pickup this month: {date_phrase}.",
            date_phrase = full_date_phrase(today, in_month[0]),
        ),
        n => {
            let parts: Vec<String> = in_month
                .iter()
                .map(|d| full_date_phrase(today, *d))
                .collect();
            format!(
                "There are {n} {label} pickups this month: {list}.",
                list = join_with_and(&parts),
            )
        }
    }
}

/// Map a `LoadError` to the right user-facing message for `stream`.
/// Mr. Green network-class failures (Network/BadStatus/Decode/Empty)
/// always render the brand-specific failure message; YAML-exhausted
/// renders the "calendar needs updating" message; BadDateString is an
/// invariant violation and panics loudly.
pub(super) fn render_load_error(stream: Stream, err: LoadError, today: NaiveDate) -> String {
    match err {
        LoadError::YamlExhausted { last_date, .. } => {
            let last = last_date.unwrap_or_else(|| today.with_day(31).unwrap_or(today));
            let next_year = last.year() + 1;
            format!(
                "I don't have collection dates after {last}. The waste calendar needs updating for {next_year}.",
            )
        }
        LoadError::YamlMissing if stream == Stream::MrGreen => {
            // Mr. Green unwired — render consistently with a network
            // failure rather than the YAML-flavour "no waste calendar"
            // message.
            MR_GREEN_NETWORK_PROSE.to_string()
        }
        LoadError::YamlMissing => no_schedule_prose(today.year()),
        LoadError::Network | LoadError::BadStatus(_) | LoadError::Decode | LoadError::Empty
            if stream == Stream::MrGreen =>
        {
            MR_GREEN_NETWORK_PROSE.to_string()
        }
        LoadError::Network | LoadError::BadStatus(_) | LoadError::Decode | LoadError::Empty => {
            // Shouldn't happen for municipal (YAML can't fail at
            // runtime), but if it does we degrade to the freshness-
            // failure message rather than expose internal state.
            no_schedule_prose(today.year())
        }
        LoadError::BadDateString(s) => panic!(
            "Mr. Green API returned an undecodable date string ({s:?}) — \
             this is an invariant violation, see mr_green_loader::parse_de_date",
        ),
    }
}

pub(super) fn render_next_date(stream: Stream, today: NaiveDate, date: NaiveDate) -> String {
    let label = stream.english();
    if date == today {
        format!(
            "{label} collection is today, {weekday}.",
            label = capitalise(label),
            weekday = weekday_name(today),
        )
    } else if date == today + Duration::days(1) {
        format!(
            "{label} collection is tomorrow, {weekday} the {ordinal}.",
            label = capitalise(label),
            weekday = weekday_name(date),
            ordinal = ordinal(date.day()),
        )
    } else {
        format!(
            "{label} collection is {date_phrase}.",
            label = capitalise(label),
            date_phrase = future_date_phrase(today, date),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_schedule_prose_names_the_year() {
        let prose = no_schedule_prose(2099);
        assert!(prose.contains("2099"));
        assert!(prose.contains("needs updating"));
    }
}
