//! Year-rollover reply tests: questions asked at the end of a year are
//! answered from the next embedded year's calendar, through the same
//! loader registry the skill dispatches against.

use chrono::NaiveDate;

use super::format::render_for_intent;
use super::intent::WasteIntent;
use crate::waste_schedule::{EmbeddedYamlLoader, Stream, StreamLoaderRegistry, WasteScheduleSet};

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn registry() -> StreamLoaderRegistry {
    StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::from_set(WasteScheduleSet::embedded())))
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/next-collection-on-new-year-s-eve
#[test]
fn next_any_on_new_years_eve_names_a_2027_date() {
    // Thu 2026-12-31: nothing left in 2026; Fri 2027-01-01 is skipped,
    // so the soonest is refuse on Tuesday 2027-01-05.
    let prose = render_for_intent(WasteIntent::NextAny, d(2026, 12, 31), &registry());
    assert!(prose.contains("refuse"), "prose: {prose}");
    assert!(prose.contains("5th of January"), "prose: {prose}");
    assert!(!prose.contains("needs updating"), "prose: {prose}");
}

#[test]
fn next_karton_reply_after_last_2026_date_names_january_2027() {
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), d(2026, 12, 4), &registry());
    assert!(prose.contains("14th of January"), "prose: {prose}");
}

#[test]
fn is_tomorrow_on_new_years_eve_looks_into_2027() {
    // Mon 2027-01-04 asked "is refuse tomorrow?" from a 2026 boot is
    // covered by the loader tests; here: Thu 2026-12-31, tomorrow is
    // the skipped Neujahr, so the answer names Tuesday the 5th.
    let prose = render_for_intent(WasteIntent::IsTomorrow(Stream::Kehricht), d(2026, 12, 31), &registry());
    assert!(prose.starts_with("No, refuse is next on"), "prose: {prose}");
    assert!(prose.contains("5th of January"), "prose: {prose}");
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/count-month-on-the-last-day-of-the-year
#[test]
fn count_month_on_new_years_eve_counts_december_without_failing() {
    // Karton's last 2026 date is 2026-12-03: December has none left.
    // Counting stays scoped to the current month — January 2027's
    // Karton is not counted, and no freshness failure is spoken.
    let prose = render_for_intent(WasteIntent::CountInMonth(Stream::Karton), d(2026, 12, 31), &registry());
    assert_eq!(prose, "There are no more cardboard pickups this month.");
}

#[test]
fn count_month_for_the_current_month_is_unchanged() {
    // Grüngut in December 2026: winter dates 9th and 23rd.
    let prose = render_for_intent(WasteIntent::CountInMonth(Stream::Gruengut), d(2026, 12, 1), &registry());
    assert!(prose.starts_with("There are 2 green waste pickups this month"), "prose: {prose}");
}

fn registry_2026_2027() -> StreamLoaderRegistry {
    StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::from_set(crate::waste_schedule::rollover_tests::years_2026_2027())))
}

#[test]
fn late_2027_karton_reply_names_2028_as_missing() {
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), d(2027, 12, 28), &registry_2026_2027());
    assert_eq!(
        prose,
        "I don't have collection dates after 2027-12-09. The waste calendar needs updating for 2028."
    );
}

#[test]
fn two_years_past_the_last_file_names_todays_year() {
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), d(2029, 3, 1), &registry_2026_2027());
    assert_eq!(prose, "I don't have a waste calendar for 2029. The schedule needs updating.");
}
