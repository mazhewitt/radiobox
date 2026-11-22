//! Intent-parsing tests for the waste-collection skill: the closed-vocab
//! claim / no-claim corpus and the tool-argument mapping. Moved verbatim
//! from the single-file skill's `mod tests`.

use chrono::Weekday;

use super::intent::{intent_from_tool_stream, parse_intent, WasteIntent};
use crate::waste_schedule::Stream;

// ── parse_intent ──

#[test]
fn parse_intent_cardboard_claims() {
    let i = parse_intent("when is the next cardboard collection?").unwrap();
    assert_eq!(i, WasteIntent::Next(Stream::Karton));
}

// spec: skill-routing/bin-day-phrasing-claims-via-regex
#[test]
fn parse_intent_bin_day_maps_to_kehricht() {
    let i = parse_intent("when's the next bin day?").unwrap();
    assert_eq!(i, WasteIntent::Next(Stream::Kehricht));
}

#[test]
fn parse_intent_german_karton() {
    let i = parse_intent("wann ist die nächste Kartonsammlung?").unwrap();
    assert_eq!(i, WasteIntent::Next(Stream::Karton));
}

#[test]
fn parse_intent_is_tomorrow_yes_no() {
    let i = parse_intent("is cardboard tomorrow?").unwrap();
    assert_eq!(i, WasteIntent::IsTomorrow(Stream::Karton));
}

#[test]
fn parse_intent_is_today_yes_no() {
    let i = parse_intent("is the paper collection today?").unwrap();
    assert_eq!(i, WasteIntent::IsToday(Stream::Papier));
}

#[test]
fn parse_intent_next_any() {
    assert_eq!(
        parse_intent("what's the next collection"),
        Some(WasteIntent::NextAny)
    );
    assert_eq!(
        parse_intent("when is the next collection?"),
        Some(WasteIntent::NextAny)
    );
}

// spec: skill-routing/unrelated-date-question-does-not-claim
#[test]
fn parse_intent_unrelated_questions_dont_claim() {
    // Per spec scenario: a bare time/date question must NOT claim.
    assert!(parse_intent("what time is it?").is_none());
    assert!(parse_intent("what's the date?").is_none());
    // Per spec: a bare "when is the next thing" without a stream noun
    // must NOT claim.
    assert!(parse_intent("when is the next thing?").is_none());
    // Weather utterance must not shadow.
    assert!(parse_intent("what's the weather like").is_none());
    // Timer.
    assert!(parse_intent("how long left on the timer").is_none());
    // BBC programme name that happens to contain ambiguous words.
    assert!(parse_intent("play the news").is_none());
}

#[test]
fn parse_intent_ambiguous_tokens_without_collection_noun_dont_claim() {
    // These all contain an ambiguous stream token (paper, leaves,
    // trash, rubbish, bins) but no explicit waste-collection noun.
    // Tightened in response to the critic finding "next paper round
    // / when do the leaves fall / bio lessons".
    assert!(parse_intent("next paper round").is_none());
    assert!(parse_intent("what is the next paper episode").is_none());
    assert!(parse_intent("when do the leaves fall").is_none());
    assert!(parse_intent("the leaves are beautiful next week").is_none());
    assert!(parse_intent("when is trash tv next on").is_none());
    assert!(parse_intent("rubbish weather today").is_none());
    assert!(parse_intent("what are my bio lessons next term").is_none());
    // "bio" was removed from the vocab entirely.
    assert!(parse_intent("bio lessons next term").is_none());
}

#[test]
fn parse_intent_ambiguous_tokens_with_collection_noun_do_claim() {
    // The same ambiguous tokens become claimable when an explicit
    // collection noun is present.
    assert_eq!(
        parse_intent("when is the next paper collection?"),
        Some(WasteIntent::Next(Stream::Papier))
    );
    assert_eq!(
        parse_intent("when is the next leaf collection?"),
        Some(WasteIntent::Next(Stream::Laub))
    );
    assert_eq!(
        parse_intent("when's the next rubbish pickup?"),
        Some(WasteIntent::Next(Stream::Kehricht))
    );
}

#[test]
fn parse_intent_long_tail_pickup_phrasing() {
    // "when do they pick up the cardboard" — the long-tail fallback
    // should still catch this when the leading regexes miss.
    let i = parse_intent("when do they pick up the cardboard").unwrap();
    assert_eq!(i, WasteIntent::Next(Stream::Karton));
}

// ── intent_from_tool_stream ──

#[test]
fn intent_from_tool_stream_maps_canonical_ids() {
    assert_eq!(
        intent_from_tool_stream("karton"),
        Some(WasteIntent::Next(Stream::Karton))
    );
    assert_eq!(intent_from_tool_stream("any"), Some(WasteIntent::NextAny));
    assert_eq!(intent_from_tool_stream("garbage"), None);
}

// ── Mr. Green claim/vocab (task 5.1, 5.4) ──

// spec: waste-collection-schedule/mr-green-en-phrasing
// spec: skill-routing/mr-green-next-date-phrasing-claims-via-regex
#[test]
fn parse_intent_mr_green_next_day_claims_as_mr_green() {
    // Spec scenario: "when is the next Mr Green day?" → Next(MrGreen).
    assert_eq!(
        parse_intent("when is the next Mr Green day?"),
        Some(WasteIntent::Next(Stream::MrGreen))
    );
    // Variant brand-name forms.
    assert_eq!(
        parse_intent("when is the next mister green collection?"),
        Some(WasteIntent::Next(Stream::MrGreen))
    );
    assert_eq!(
        parse_intent("when's the next mr. green pickup?"),
        Some(WasteIntent::Next(Stream::MrGreen))
    );
}

// spec: skill-routing/mr-green-is-day-phrasing-claims-via-regex
#[test]
fn parse_intent_mr_green_is_on_weekday_claims_as_is_on_weekday() {
    // Spec scenario: "is it Mr Green day on Monday?" → IsOnWeekday(MrGreen, Mon).
    assert_eq!(
        parse_intent("is it Mr Green day on Monday?"),
        Some(WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Mon))
    );
    assert_eq!(
        parse_intent("is Tuesday a Mr Green day?"),
        Some(WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Tue))
    );
}

#[test]
fn parse_intent_mr_green_de_phrasing() {
    // Spec scenario: "wann ist die nächste Mr Green Abholung?" → Next(MrGreen).
    assert_eq!(
        parse_intent("wann ist die nächste Mr Green Abholung?"),
        Some(WasteIntent::Next(Stream::MrGreen))
    );
}

// ── Count-month (tasks 4.4, 5.2, 5.4) ──

// spec: skill-routing/mr-green-count-month-phrasing-claims-via-regex
#[test]
fn parse_intent_count_month_mr_green_claims() {
    assert_eq!(
        parse_intent("how many Mr Green days this month?"),
        Some(WasteIntent::CountInMonth(Stream::MrGreen))
    );
}

// spec: skill-routing/count-month-for-municipal-stream-claims-via-regex
#[test]
fn parse_intent_count_month_cardboard_claims() {
    // Spec scenario: count-month for municipal stream — cardboard.
    assert_eq!(
        parse_intent("how many cardboard pickups this month?"),
        Some(WasteIntent::CountInMonth(Stream::Karton))
    );
    assert_eq!(
        parse_intent("how many paper collections this month?"),
        Some(WasteIntent::CountInMonth(Stream::Papier))
    );
}

#[test]
fn parse_intent_count_month_de_phrasing_claims() {
    assert_eq!(
        parse_intent("wie viele Mr Green Tage diesen Monat?"),
        Some(WasteIntent::CountInMonth(Stream::MrGreen))
    );
}

// ── Cross-stream pickup phrasing (task 5.3, 5.5) ──

// spec: waste-collection-schedule/brand-name-less-generic-phrasing-cross-stream
// spec: skill-routing/cross-stream-next-pickup-claims-as-next-any-not-mr-green
#[test]
fn parse_intent_cross_stream_pickup_routes_to_next_any() {
    // Spec scenario: "what's the next pickup?" (no brand, no stream
    // noun) MUST resolve to NextAny — NOT MrGreen.
    assert_eq!(
        parse_intent("what's the next pickup?"),
        Some(WasteIntent::NextAny)
    );
    assert_eq!(
        parse_intent("when is the next pickup?"),
        Some(WasteIntent::NextAny)
    );
    // The legacy "collection" form still routes to NextAny.
    assert_eq!(
        parse_intent("what's the next collection?"),
        Some(WasteIntent::NextAny)
    );
}

#[test]
fn intent_from_tool_stream_maps_mr_green() {
    assert_eq!(
        intent_from_tool_stream("mr_green"),
        Some(WasteIntent::Next(Stream::MrGreen))
    );
}

// ── Non-claim regression (task 5.5) ──

// spec: waste-collection-schedule/brand-name-less-generic-phrasing-cross-stream
// spec: skill-routing/cross-stream-next-pickup-claims-as-next-any-not-mr-green
#[test]
fn bare_next_pickup_does_not_resolve_to_mr_green() {
    // CRITICAL: brand-name-less generic queries MUST NOT resolve as
    // MrGreen. They must resolve to NextAny (cross-stream).
    match parse_intent("when is the next pickup?") {
        Some(WasteIntent::NextAny) => (),
        other => panic!("expected NextAny, got {other:?}"),
    }
    match parse_intent("what's the next pickup?") {
        Some(WasteIntent::NextAny) => (),
        other => panic!("expected NextAny, got {other:?}"),
    }
    // "when is the next collection?" — same shape, legacy form.
    match parse_intent("when is the next collection?") {
        Some(WasteIntent::NextAny) => (),
        other => panic!("expected NextAny, got {other:?}"),
    }
}
