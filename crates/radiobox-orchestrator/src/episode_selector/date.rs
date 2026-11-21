//! Deterministic utterance → `NaiveDate` parser for the Spotify episode
//! selector. Pure functions only — no LLM, no clock; `today` is injected
//! so the selection path stays unit-testable against a fixed date (mirrors
//! `waste_schedule.rs`'s `today: NaiveDate` pattern). See
//! `add-spotify-episode-selector` design D4.
//!
//! Supported forms: "yesterday", a bare weekday name (most recent past
//! occurrence, strictly before today), "last <weekday>" (same as the bare
//! weekday), and "last week" (7 days back).

use chrono::{Datelike, Duration, NaiveDate, Weekday};

/// The recognised shape of a relative-date token, independent of `today`.
/// Recognising the *form* needs no date; resolving it to a concrete
/// `NaiveDate` does. Splitting the two lets `classify_episode_selector`
/// decide "this is a date token" without a clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelKind {
    Yesterday,
    LastWeek,
    /// Most recent past occurrence of this weekday (strictly before today).
    Weekday(Weekday),
}

/// Map a normalised weekday word (full name only, lowercase) to a chrono
/// `Weekday`. Abbreviations are intentionally not accepted — the scoped
/// LLM emits the spoken full word.
fn weekday_from_word(word: &str) -> Option<Weekday> {
    Some(match word {
        "monday" => Weekday::Mon,
        "tuesday" => Weekday::Tue,
        "wednesday" => Weekday::Wed,
        "thursday" => Weekday::Thu,
        "friday" => Weekday::Fri,
        "saturday" => Weekday::Sat,
        "sunday" => Weekday::Sun,
        _ => return None,
    })
}

/// Classify a token's relative-date *form*. `None` when the token is not a
/// relative-date phrase (the caller then treats it as a non-date selector).
fn rel_kind(token: &str) -> Option<RelKind> {
    let t = token.trim().to_ascii_lowercase();
    match t.as_str() {
        "yesterday" => Some(RelKind::Yesterday),
        "last week" => Some(RelKind::LastWeek),
        other => {
            // "last <weekday>" is treated the same as a bare weekday: the
            // most recent past occurrence.
            let word = other.strip_prefix("last ").unwrap_or(other);
            weekday_from_word(word).map(RelKind::Weekday)
        }
    }
}

/// True iff `token` is a relative-date phrase this parser understands.
/// Today-independent — used by `classify_episode_selector` to route a
/// token into the date branch without needing a clock.
pub fn is_relative_date_token(token: &str) -> bool {
    rel_kind(token).is_some()
}

/// Resolve a relative-date token against `today`. Returns `None` for tokens
/// this parser does not recognise (kept consistent with
/// [`is_relative_date_token`]).
pub fn parse_relative_date(token: &str, today: NaiveDate) -> Option<NaiveDate> {
    match rel_kind(token)? {
        RelKind::Yesterday => Some(today - Duration::days(1)),
        RelKind::LastWeek => Some(today - Duration::days(7)),
        RelKind::Weekday(target) => Some(most_recent_past_weekday(today, target)),
    }
}

/// The most recent occurrence of `target` strictly before `today`. When
/// `today` itself is `target`, this returns a week earlier (the previous
/// occurrence) — "Monday" said on a Monday means last Monday.
fn most_recent_past_weekday(today: NaiveDate, target: Weekday) -> NaiveDate {
    let today_idx = today.weekday().num_days_from_monday() as i64;
    let target_idx = target.num_days_from_monday() as i64;
    let mut back = (today_idx - target_idx).rem_euclid(7);
    if back == 0 {
        back = 7;
    }
    today - Duration::days(back)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn yesterday_is_one_day_back() {
        assert_eq!(
            parse_relative_date("yesterday", d(2026, 5, 31)),
            Some(d(2026, 5, 30))
        );
    }

    #[test]
    fn last_week_is_seven_days_back() {
        assert_eq!(
            parse_relative_date("last week", d(2026, 5, 31)),
            Some(d(2026, 5, 24))
        );
    }

    // spec: spotify-playback/monday-selects-the-most-recent-past-monday-s-episode
    #[test]
    fn weekday_from_sunday_picks_most_recent_past_monday() {
        // Spec scenario: today Sunday 2026-05-31 → Monday = 2026-05-25.
        assert_eq!(
            parse_relative_date("Monday", d(2026, 5, 31)),
            Some(d(2026, 5, 25))
        );
    }

    #[test]
    fn same_weekday_resolves_to_a_week_earlier() {
        // 2026-05-25 is a Monday. "Monday" said on a Monday = last Monday.
        assert_eq!(
            parse_relative_date("monday", d(2026, 5, 25)),
            Some(d(2026, 5, 18))
        );
    }

    #[test]
    fn last_weekday_matches_bare_weekday() {
        assert_eq!(
            parse_relative_date("last monday", d(2026, 5, 31)),
            parse_relative_date("monday", d(2026, 5, 31)),
        );
    }

    #[test]
    fn case_insensitive_and_trimmed() {
        assert_eq!(
            parse_relative_date("  YESTERDAY ", d(2026, 5, 31)),
            Some(d(2026, 5, 30))
        );
    }

    #[test]
    fn unrecognised_token_is_none() {
        assert_eq!(parse_relative_date("the", d(2026, 5, 31)), None);
        assert_eq!(parse_relative_date("previous", d(2026, 5, 31)), None);
        assert!(!is_relative_date_token("the"));
        assert!(is_relative_date_token("Tuesday"));
    }
}
