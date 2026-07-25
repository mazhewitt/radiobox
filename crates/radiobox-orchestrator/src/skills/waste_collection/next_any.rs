//! The cross-stream "what's the next collection?" answer: walk every
//! stream through the loader registry, pick the soonest date, and keep
//! a Mr. Green outage from swallowing the municipal answer.

use chrono::{Datelike, NaiveDate};

use super::date_phrase::full_date_phrase;
use super::format::{no_schedule_prose, MR_GREEN_NETWORK_PROSE};
use crate::waste_schedule::{LoadError, Stream, StreamLoaderRegistry};

/// Cross-stream "next collection" — iterate every stream through the
/// registry, find the soonest first-date. Mr. Green's failure is
/// isolated per the freshness-failure spec: a network failure tags an
/// acknowledgement onto the municipal answer rather than failing the
/// whole reply.
pub(super) fn render_next_any(registry: &StreamLoaderRegistry, today: NaiveDate) -> String {
    let mut best_municipal: Option<(Stream, NaiveDate)> = None;
    let mut best_mr_green: Option<NaiveDate> = None;
    let mut mr_green_failed = false;
    let mut last_yaml_exhausted: Option<NaiveDate> = None;
    let mut municipal_yaml_missing = false;

    for &stream in Stream::all() {
        match registry.dates(stream, today) {
            Ok(dates) => {
                let first = dates[0];
                if stream == Stream::MrGreen {
                    best_mr_green = Some(first);
                } else {
                    best_municipal = match best_municipal {
                        None => Some((stream, first)),
                        Some((_, d)) if first < d => Some((stream, first)),
                        cur => cur,
                    };
                }
            }
            Err(LoadError::YamlExhausted { last_date, .. }) => {
                if let Some(d) = last_date {
                    last_yaml_exhausted = Some(last_yaml_exhausted.map_or(d, |cur| cur.max(d)));
                }
            }
            Err(LoadError::YamlMissing) if stream == Stream::MrGreen => {
                // Mr. Green is unwired (e.g. boot-time failure to
                // build the reqwest client, or test harnesses with
                // no client attached). Silent — this is "no source
                // configured", not a transient outage worth surfacing
                // on a cross-stream answer.
            }
            Err(LoadError::YamlMissing) => {
                // No municipal YAML for the current year. Tracked
                // separately from YamlExhausted so the no-answer
                // branch below can render the "no waste calendar"
                // prose rather than fabricating a past date.
                municipal_yaml_missing = true;
            }
            Err(_) if stream == Stream::MrGreen => {
                mr_green_failed = true;
            }
            Err(_) => {
                // Other transient errors on municipal streams are
                // silently dropped — `next_any` just picks the next
                // eligible stream, matching the prior behaviour.
            }
        }
    }

    // Pick the soonest across both pools.
    let best: Option<(Stream, NaiveDate)> = match (best_municipal, best_mr_green) {
        (None, None) => None,
        (Some(m), None) => Some(m),
        (None, Some(d)) => Some((Stream::MrGreen, d)),
        (Some((_, md)), Some(gd)) if gd < md => Some((Stream::MrGreen, gd)),
        (Some(m), Some(_)) => Some(m),
    };

    match best {
        Some((stream, date)) => {
            let core = format!(
                "The next collection is {label}, on {date_phrase}.",
                label = stream.english(),
                date_phrase = full_date_phrase(today, date),
            );
            if mr_green_failed && stream != Stream::MrGreen {
                format!("{core} I couldn't check Mr. Green just now.")
            } else {
                core
            }
        }
        None => {
            // Nothing answerable from any stream. Three sub-cases the
            // user can hit; pick the message that matches the actual
            // cause rather than fabricating a freshness date.
            let ack = if mr_green_failed {
                " I couldn't check Mr. Green just now."
            } else {
                ""
            };
            if let Some(last) = last_yaml_exhausted {
                let next_year = last.year() + 1;
                format!(
                    "I don't have collection dates after {last}. The waste calendar needs updating for {next_year}.{ack}",
                )
            } else if municipal_yaml_missing {
                format!("{prose}{ack}", prose = no_schedule_prose(today.year()))
            } else {
                // Only Mr. Green failed and there is no municipal
                // calendar context to anchor on — degrade cleanly.
                MR_GREEN_NETWORK_PROSE.to_string()
            }
        }
    }
}
