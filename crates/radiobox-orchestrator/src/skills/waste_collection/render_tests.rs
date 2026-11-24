//! Reply-template tests for the waste-collection skill: the municipal
//! rendering shapes and the freshness-failure wording. Moved verbatim
//! from the single-file skill's `mod tests`.

use chrono::NaiveDate;

use super::format::render_for_intent;
use super::intent::WasteIntent;
use super::tests_common::yaml_only_registry;
use crate::waste_schedule::Stream;

// ── Reply templates (Task 6.2 snapshot equivalents) ──

// spec: waste-collection-schedule/specific-stream-future-date-in-same-year
#[test]
fn renders_specific_stream_future_date() {
    let reg = yaml_only_registry();
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
    // 2026-07-02 is a Thursday, more than 7 days out — no "next" prefix.
    assert!(prose.contains("Cardboard collection is Thursday"));
    assert!(prose.contains("the 2nd of July"));
}

// spec: waste-collection-schedule/specific-stream-collection-is-today
#[test]
fn renders_today_when_today_is_collection_day() {
    let reg = yaml_only_registry();
    // 2026-05-19 is a Tuesday — Kehricht collection day.
    let today = NaiveDate::from_ymd_opt(2026, 5, 19).unwrap();
    let prose = render_for_intent(WasteIntent::Next(Stream::Kehricht), today, &reg);
    assert!(prose.contains("today"));
    assert!(prose.contains("Tuesday"));
}

#[test]
fn renders_tomorrow_when_tomorrow_is_collection_day() {
    let reg = yaml_only_registry();
    // 2026-05-20 (Wed). Next Kehricht is Friday 2026-05-22. That's
    // not "tomorrow" — but next Karton is 2026-05-21 (Thu), which
    // IS tomorrow.
    let today = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
    assert!(prose.contains("tomorrow"));
    assert!(prose.contains("Thursday"));
}

#[test]
fn renders_next_any_picks_soonest() {
    let reg = yaml_only_registry();
    // 2026-05-18 (Mon). Next Kehricht is Tue 19 — that's the soonest
    // upcoming across streams.
    let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    assert!(prose.contains("refuse"), "got: {prose}");
    assert!(prose.contains("tomorrow"), "got: {prose}");
}

#[test]
fn renders_freshness_failure() {
    let reg = yaml_only_registry();
    // Today is in 2027 but the schedule only covers 2026. The
    // "needs updating for" year MUST be 2027 (the year after the
    // last covered date 2026-12-31), not 2028. See critic-blocking
    // #1 — the bug was computing the year from `today` instead of
    // `last_covered`.
    let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    assert!(prose.starts_with("I don't have collection dates after"));
    assert!(
        prose.contains("2027"),
        "freshness-failure prose must name the year-after-last \
         ({prose})"
    );
    assert!(
        !prose.contains("2028"),
        "freshness-failure must not skip a year ({prose})"
    );
}

#[test]
fn freshness_failure_text_matches_spec_scenario() {
    // Spec scenario "Karton — past end of year":
    //   today=2027-01-05, only 2026 calendar embedded
    //   → "I don't have collection dates after 2026-12-10.
    //      The waste calendar needs updating for 2027."
    let reg = yaml_only_registry();
    let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
    let prose = render_for_intent(WasteIntent::Next(Stream::Papier), today, &reg);
    assert!(
        prose.contains("2026-12-10"),
        "Papier last-covered date should be named: {prose}"
    );
    assert!(
        prose.contains("updating for 2027"),
        "Spec scenario wording: {prose}"
    );
}

// spec: waste-collection-schedule/karton-past-end-of-year
#[test]
fn karton_past_end_of_year_names_last_karton_date_and_next_year() {
    // today=2027-01-05, only kuesnacht_2026.yaml embedded; the last
    // Karton date in that calendar is 2026-12-03.
    let reg = yaml_only_registry();
    let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
    assert_eq!(
        prose,
        "I don't have collection dates after 2026-12-03. \
         The waste calendar needs updating for 2027."
    );
}

#[test]
fn renders_is_tomorrow_yes() {
    let reg = yaml_only_registry();
    // 2026-05-20 (Wed); tomorrow is 2026-05-21 = next Karton.
    let today = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();
    let prose = render_for_intent(WasteIntent::IsTomorrow(Stream::Karton), today, &reg);
    assert!(prose.starts_with("Yes, cardboard"));
    assert!(prose.contains("tomorrow"));
}

#[test]
fn renders_is_tomorrow_no_with_next_date() {
    let reg = yaml_only_registry();
    // 2026-05-20 (Wed); next Papier is 2026-05-28 (Thu) — not tomorrow.
    let today = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();
    let prose = render_for_intent(WasteIntent::IsTomorrow(Stream::Papier), today, &reg);
    assert!(prose.starts_with("No, paper"));
    assert!(prose.contains("28th of May"));
}
