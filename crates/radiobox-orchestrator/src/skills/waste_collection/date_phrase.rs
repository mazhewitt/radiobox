//! Spoken date phrasing for the waste-collection skill: the natural
//! "next Thursday, the 2nd of July" forms every reply template shares,
//! plus the small English helpers they lean on.

use chrono::{Datelike, Duration, NaiveDate};

/// Full natural date phrase used for "is X tomorrow/today" negatives and
/// `next_any` ("…on Tuesday the 26th of May").
pub(super) fn full_date_phrase(today: NaiveDate, date: NaiveDate) -> String {
    if date == today {
        format!("today, {}", weekday_name(today))
    } else if date == today + Duration::days(1) {
        format!(
            "tomorrow, {weekday} the {ordinal}",
            weekday = weekday_name(date),
            ordinal = ordinal(date.day()),
        )
    } else {
        future_date_phrase(today, date)
    }
}

/// Phrase for a future date: "next Thursday, the 2nd of July".
pub(super) fn future_date_phrase(today: NaiveDate, date: NaiveDate) -> String {
    let days_off = (date - today).num_days();
    let lead = if (1..=7).contains(&days_off) {
        format!("next {}", weekday_name(date))
    } else {
        weekday_name(date).to_string()
    };
    format!(
        "{lead}, the {ordinal} of {month}",
        ordinal = ordinal(date.day()),
        month = month_name(date.month()),
    )
}

pub(super) fn weekday_name(d: NaiveDate) -> &'static str {
    match d.weekday() {
        chrono::Weekday::Mon => "Monday",
        chrono::Weekday::Tue => "Tuesday",
        chrono::Weekday::Wed => "Wednesday",
        chrono::Weekday::Thu => "Thursday",
        chrono::Weekday::Fri => "Friday",
        chrono::Weekday::Sat => "Saturday",
        chrono::Weekday::Sun => "Sunday",
    }
}

pub(super) fn month_name(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

pub(super) fn ordinal(day: u32) -> String {
    let suffix = match (day % 100, day % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{day}{suffix}")
}

pub(super) fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub(super) fn join_with_and(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        _ => {
            let head = items[..items.len() - 1].join(", ");
            format!("{head}, and {}", items[items.len() - 1])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinal_handles_teens_correctly() {
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(4), "4th");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(12), "12th");
        assert_eq!(ordinal(13), "13th");
        assert_eq!(ordinal(21), "21st");
        assert_eq!(ordinal(22), "22nd");
        assert_eq!(ordinal(23), "23rd");
    }
}
