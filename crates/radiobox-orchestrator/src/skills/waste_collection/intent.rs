//! Intent parsing for the waste-collection skill: the `WasteIntent`
//! shape, the closed-vocab regex table that recognises the household's
//! phrasings, and the tool-argument mapping used by the aggregator
//! dispatch path.

use std::sync::LazyLock;

use chrono::Weekday;
use regex::Regex;

use super::vocab::{
    match_token, parse_stream, resolve_stream_with_context, token_is_in_day_phrasing,
    utterance_has_collection_noun, utterance_has_disposal_locator, utterance_has_put_out,
};
use crate::skills::shared::normalise_utterance;
use crate::waste_schedule::Stream;

/// What flavour of waste-collection question the user asked. Drives the
/// reply template: a `Next` query renders "X is next on …", an `IsToday`
/// query renders a direct yes/no with the next date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WasteIntent {
    Next(Stream),
    NextAny,
    IsToday(Stream),
    IsTomorrow(Stream),
    /// "Is it <stream> day on <weekday>?" — matches the next upcoming
    /// instance of that weekday and reports whether it is a collection
    /// date for the given stream.
    IsOnWeekday(Stream, Weekday),
    /// "How many <stream> days this month?" — filters the loader's
    /// upcoming-date list to the current calendar month.
    CountInMonth(Stream),
}

impl WasteIntent {
    pub(super) fn stream(self) -> Option<Stream> {
        match self {
            WasteIntent::Next(s)
            | WasteIntent::IsToday(s)
            | WasteIntent::IsTomorrow(s)
            | WasteIntent::IsOnWeekday(s, _)
            | WasteIntent::CountInMonth(s) => Some(s),
            WasteIntent::NextAny => None,
        }
    }

    pub(super) fn diagnostic_id(self) -> &'static str {
        match self {
            WasteIntent::Next(_) => "next",
            WasteIntent::NextAny => "next_any",
            WasteIntent::IsToday(_) => "is_today",
            WasteIntent::IsTomorrow(_) => "is_tomorrow",
            WasteIntent::IsOnWeekday(_, _) => "is_on_weekday",
            WasteIntent::CountInMonth(_) => "count_in_month",
        }
    }
}

/// Map a tool-call `stream` argument (canonical id from the schema, or
/// the wildcard `any`) to a `WasteIntent`. Used by the aggregator-tool
/// dispatch path.
pub(super) fn intent_from_tool_stream(stream: &str) -> Option<WasteIntent> {
    match stream {
        "karton" => Some(WasteIntent::Next(Stream::Karton)),
        "papier" => Some(WasteIntent::Next(Stream::Papier)),
        "kehricht" => Some(WasteIntent::Next(Stream::Kehricht)),
        "gruengut" => Some(WasteIntent::Next(Stream::Gruengut)),
        "christbaum" => Some(WasteIntent::Next(Stream::Christbaum)),
        "laub" => Some(WasteIntent::Next(Stream::Laub)),
        "sonderabfall_kuesnacht" => Some(WasteIntent::Next(Stream::SonderabfallKuesnacht)),
        "mr_green" => Some(WasteIntent::Next(Stream::MrGreen)),
        "any" => Some(WasteIntent::NextAny),
        _ => None,
    }
}

// Closed-vocab regexes. We do NOT match bare "when is the next thing"
// (no stream token) — the spec is explicit: a stream token (or the
// "next collection" phrasing) is required. This keeps the skill from
// shadowing weather / timer / BBC claims.
static IS_TOMORROW_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bis(?:\s+the)?\s+(?P<frag>.+?)\s+(?:collection\s+)?tomorrow\??$").unwrap()
});
static IS_TODAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bis(?:\s+the)?\s+(?P<frag>.+?)\s+(?:collection\s+)?today\??$").unwrap()
});
static NEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:when(?:'s|\s+is)?(?:\s+the)?\s+(?:next\s+)?(?P<frag>.+?)|next\s+(?P<frag2>.+?))(?:\s+(?:pickup|collection|sammlung|abfuhr))?\??$",
    )
    .unwrap()
});
// Cross-stream "next collection/pickup" with no stream noun. Per spec
// scenario "Cross-stream 'next pickup' claims as next_any": "what's
// the next pickup?" must resolve to NextAny, NOT to MrGreen. So the
// pattern accepts both "collection" and "pickup" as the trailing noun.
static NEXT_ANY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:what(?:'s|\s+is)?(?:\s+the)?\s+next\s+(?:collection|pickup)|when(?:'s|\s+is)?(?:\s+the)?\s+next\s+(?:waste\s+)?(?:collection|pickup))\??$",
    )
    .unwrap()
});
static GERMAN_NEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:wann\s+(?:ist|kommt)\s+(?:die|der)\s+n[äa]chste\s+(?P<frag>.+?))(?:\s*sammlung|\s*abfuhr)?\??$").unwrap()
});
// "Is it Mr Green day on Monday?" / "Is it cardboard collection on
// Thursday?" — bind a stream fragment to a target weekday.
static IS_ON_WEEKDAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bis\s+(?:it\s+)?(?P<frag>.+?)\s+(?:day\s+|collection\s+|pickup\s+)?on\s+(?P<weekday>monday|tuesday|wednesday|thursday|friday|saturday|sunday)\??$",
    )
    .unwrap()
});
// "Is Tuesday a Mr Green day?" — inverted shape.
static WEEKDAY_IS_DAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bis\s+(?P<weekday>monday|tuesday|wednesday|thursday|friday|saturday|sunday)\s+a\s+(?P<frag>.+?)\s+(?:day|collection|pickup)\??$",
    )
    .unwrap()
});
// "How many Mr Green days this month?" / "how many cardboard
// pickups this month?". The trailing noun ("days", "pickups",
// "collections") plus "this month" anchors it to the count-month
// intent.
static COUNT_MONTH_EN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bhow\s+many\s+(?P<frag>.+?)\s+(?:days|pickups|collections)\s+(?:this|in\s+(?:this|the))\s+month\??$",
    )
    .unwrap()
});
// "Wie viele Mr Green Tage diesen Monat?" — DE shape.
static COUNT_MONTH_DE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bwie\s+viele\s+(?P<frag>.+?)(?:[\s-](?:tage|abholungen|sammlungen))?\s+(?:diesen|in\s+diesem)\s+monat\??$",
    )
    .unwrap()
});

fn parse_weekday(s: &str) -> Option<Weekday> {
    match s.to_lowercase().as_str() {
        "monday" => Some(Weekday::Mon),
        "tuesday" => Some(Weekday::Tue),
        "wednesday" => Some(Weekday::Wed),
        "thursday" => Some(Weekday::Thu),
        "friday" => Some(Weekday::Fri),
        "saturday" => Some(Weekday::Sat),
        "sunday" => Some(Weekday::Sun),
        _ => None,
    }
}

/// Parse `utt` into a `WasteIntent`. Returns `None` when the utterance
/// doesn't look like a waste-collection query. Ambiguous single-word
/// stream tokens (paper, leaves, trash, rubbish, bins, hazardous) only
/// claim when the utterance also contains an explicit waste-collection
/// noun (collection / pickup / pick up / abfuhr / sammlung / abholung).
pub(super) fn parse_intent(utt: &str) -> Option<WasteIntent> {
    let n = normalise_utterance(utt);

    // 1. Stream-less "what's the next collection/pickup".
    if NEXT_ANY_RE.is_match(&n) {
        return Some(WasteIntent::NextAny);
    }

    // 2. Count-month — "how many <stream> days/pickups/collections
    //    this month?" / "wie viele <stream> diesen Monat?". Mr. Green
    //    brand-name tokens flow through the same vocab.
    if let Some(caps) = COUNT_MONTH_EN_RE.captures(&n) {
        if let Some(s) = resolve_stream_with_context(&caps["frag"], &n) {
            return Some(WasteIntent::CountInMonth(s));
        }
    }
    if let Some(caps) = COUNT_MONTH_DE_RE.captures(&n) {
        if let Some(s) = parse_stream(&caps["frag"]) {
            return Some(WasteIntent::CountInMonth(s));
        }
    }

    // 3. Weekday yes/no — "is it <stream> day on <weekday>?" / "is
    //    <weekday> a <stream> day?". Reported via IsOnWeekday so the
    //    reply names the specific weekday's date.
    if let Some(caps) = IS_ON_WEEKDAY_RE.captures(&n) {
        if let (Some(s), Some(wd)) = (
            resolve_stream_with_context(&caps["frag"], &n),
            parse_weekday(&caps["weekday"]),
        ) {
            return Some(WasteIntent::IsOnWeekday(s, wd));
        }
    }
    if let Some(caps) = WEEKDAY_IS_DAY_RE.captures(&n) {
        if let (Some(s), Some(wd)) = (
            resolve_stream_with_context(&caps["frag"], &n),
            parse_weekday(&caps["weekday"]),
        ) {
            return Some(WasteIntent::IsOnWeekday(s, wd));
        }
    }

    // 4. Today/tomorrow yes/no.
    if let Some(caps) = IS_TODAY_RE.captures(&n) {
        if let Some(s) = resolve_stream_with_context(&caps["frag"], &n) {
            return Some(WasteIntent::IsToday(s));
        }
    }
    if let Some(caps) = IS_TOMORROW_RE.captures(&n) {
        if let Some(s) = resolve_stream_with_context(&caps["frag"], &n) {
            return Some(WasteIntent::IsTomorrow(s));
        }
    }

    // 5. German "wann ist die nächste …" — compound nouns
    //    (Kartonsammlung, Grüngutabfuhr, Laubabfuhr) already carry the
    //    collection noun, so ambiguity isn't an issue here.
    if let Some(caps) = GERMAN_NEXT_RE.captures(&n) {
        if let Some(s) = parse_stream(&caps["frag"]) {
            return Some(WasteIntent::Next(s));
        }
    }

    // 6. "when's the next <stream>" / "next <stream>". Apply the
    //    ambiguity rule: single ambiguous tokens (paper, leaves, ...)
    //    require an explicit collection noun somewhere in the utterance.
    if let Some(caps) = NEXT_RE.captures(&n) {
        let frag = caps
            .name("frag")
            .or_else(|| caps.name("frag2"))
            .map(|m| m.as_str())
            .unwrap_or("");
        if let Some(s) = resolve_stream_with_context(frag, &n) {
            return Some(WasteIntent::Next(s));
        }
    }

    // 5. Long-tail: utterance contains a recognisable stream token AND
    //    one of the waste-context indicators:
    //    - explicit collection noun ("collection", "collect", "pickup",
    //      "pick up", "abfuhr", "sammlung", "abholung")
    //    - "<token> day" idiom ("trash day", "garbage day", "rubbish day")
    //    - disposal locator ("on the street", "am Strassenrand")
    //    - "put the X out" idiom
    //
    //    Generic temporal keywords like "when" / "next" are NOT enough
    //    — they would admit "when do the leaves fall" or "next paper
    //    round".
    if let Some(tok) = match_token(&n) {
        if utterance_has_collection_noun(&n)
            || token_is_in_day_phrasing(tok.token, &n)
            || utterance_has_disposal_locator(&n)
            || utterance_has_put_out(tok.token, &n)
        {
            return Some(WasteIntent::Next(tok.stream));
        }
    }
    None
}
