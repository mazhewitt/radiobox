//! Shared duration parser used by `timer` (e.g. "set a 10 minute timer")
//! and `playback_control::seek` (e.g. "rewind 5 minutes"). Returns the
//! parsed duration as `u64` seconds; the seek caller wraps the sign from
//! its verb. Returns `None` for unrecognised forms — callers fall
//! through to the LLM aggregator on `None`.

use std::sync::LazyLock;

use regex::Regex;

pub fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim();
    match s {
        "half an hour" | "half hour" | "a half hour" => return Some(1800),
        "half a minute" => return Some(30),
        "an hour and a half" | "a hour and a half" | "one and a half hours" => return Some(5400),
        _ => {}
    }
    if let Some(caps) = HALF_RE.captures(s) {
        let n_str = caps.name("n")?.as_str();
        let unit = caps.name("u")?.as_str();
        let n = word_to_int(n_str)?;
        let unit_secs = unit_to_secs(unit)?;
        return Some(n * unit_secs + unit_secs / 2);
    }
    if let Some(secs) = parse_compound_number_unit(s) {
        return Some(secs);
    }
    let caps = NUMBER_UNIT_RE.captures(s)?;
    let n_str = caps.name("n")?.as_str();
    let unit = caps.name("u")?.as_str();
    let n = word_to_int(n_str)?;
    let unit_secs = unit_to_secs(unit)?;
    Some(n * unit_secs)
}

/// Handles compound number words like "twenty five" / "twenty-five" /
/// "ninety nine" — common in voice transcripts ("rewind twenty-five
/// minutes", "fast forward ninety seconds" already works via the single
/// number word "ninety", but "twenty five" needs joining).
fn parse_compound_number_unit(s: &str) -> Option<u64> {
    let caps = COMPOUND_NUMBER_UNIT_RE.captures(s)?;
    let tens = caps.name("tens")?.as_str();
    let ones = caps.name("ones")?.as_str();
    let unit = caps.name("u")?.as_str();
    let tens_n = match tens {
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "seventy" => 70,
        "eighty" => 80,
        "ninety" => 90,
        _ => return None,
    };
    let ones_n = match ones {
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        _ => return None,
    };
    let unit_secs = unit_to_secs(unit)?;
    Some((tens_n + ones_n) * unit_secs)
}

static HALF_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<n>[a-z]+|\d+) and a half (?P<u>seconds?|minutes?|hours?)$").unwrap()
});

static NUMBER_UNIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<n>\d+|an?|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety)\s+(?P<u>seconds?|minutes?|hours?|secs?|mins?|hrs?)$"
    ).unwrap()
});

static COMPOUND_NUMBER_UNIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<tens>twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety)[\s\-](?P<ones>one|two|three|four|five|six|seven|eight|nine)\s+(?P<u>seconds?|minutes?|hours?|secs?|mins?|hrs?)$"
    ).unwrap()
});

fn unit_to_secs(u: &str) -> Option<u64> {
    Some(match u {
        "second" | "seconds" | "sec" | "secs" => 1,
        "minute" | "minutes" | "min" | "mins" => 60,
        "hour" | "hours" | "hr" | "hrs" => 3600,
        _ => return None,
    })
}

fn word_to_int(s: &str) -> Option<u64> {
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    Some(match s {
        "a" | "an" | "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "seventy" => 70,
        "eighty" => 80,
        "ninety" => 90,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::parse_duration;

    #[test]
    fn parses_digit_seconds() {
        assert_eq!(parse_duration("30 seconds"), Some(30));
        assert_eq!(parse_duration("1 second"), Some(1));
        assert_eq!(parse_duration("90 seconds"), Some(90));
    }

    #[test]
    fn parses_digit_minutes() {
        assert_eq!(parse_duration("1 minute"), Some(60));
        assert_eq!(parse_duration("5 minutes"), Some(300));
        assert_eq!(parse_duration("10 minutes"), Some(600));
    }

    // spec: skill-routing/rewind-an-hour-claims-with-the-shared-parse-duration
    #[test]
    fn parses_word_hours() {
        assert_eq!(parse_duration("an hour"), Some(3600));
        assert_eq!(parse_duration("one hour"), Some(3600));
        assert_eq!(parse_duration("two hours"), Some(7200));
    }

    #[test]
    fn parses_half_phrases() {
        assert_eq!(parse_duration("half an hour"), Some(1800));
        assert_eq!(parse_duration("an hour and a half"), Some(5400));
        assert_eq!(parse_duration("half a minute"), Some(30));
    }

    // spec: skill-routing/fast-forward-twenty-five-minutes-claims-with-a-number-word
    #[test]
    fn parses_compound_number_words() {
        assert_eq!(parse_duration("twenty-five minutes"), Some(1500));
        assert_eq!(parse_duration("twenty five minutes"), Some(1500));
        assert_eq!(parse_duration("ninety seconds"), Some(90));
        assert_eq!(parse_duration("two minutes"), Some(120));
    }

    #[test]
    fn parses_unit_aliases() {
        assert_eq!(parse_duration("30 secs"), Some(30));
        assert_eq!(parse_duration("5 mins"), Some(300));
        assert_eq!(parse_duration("2 hrs"), Some(7200));
    }

    #[test]
    fn rejects_unparseable() {
        assert_eq!(parse_duration("a bit"), None);
        assert_eq!(parse_duration("some"), None);
        assert_eq!(parse_duration("a while"), None);
        assert_eq!(parse_duration(""), None);
    }
}
