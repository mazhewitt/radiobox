//! Reply-template tests for the waste-collection skill that pin the
//! date each answer names: tomorrow, yes/no, next-any (municipal wins),
//! and count-month for a municipal stream.

use chrono::NaiveDate;

use super::format::render_for_intent;
use super::intent::WasteIntent;
use super::tests_common::{registry_with_mr_green, yaml_only_registry};
use crate::skills::mr_green_loader::test_doubles::FakeMrGreenClient;
use crate::waste_schedule::Stream;

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

// spec: waste-collection-schedule/specific-stream-collection-is-tomorrow
#[test]
fn tomorrow_reply_names_weekday_and_date() {
    // 2026-05-20 (Wed); next Karton is 2026-05-21 (Thu) = tomorrow.
    let reg = yaml_only_registry();
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), day(2026, 5, 20), &reg);
    assert_eq!(prose, "Cardboard collection is tomorrow, Thursday the 21st.");
}

// spec: waste-collection-schedule/yes-no-is-cardboard-tomorrow
#[test]
fn is_today_yes_and_no_with_next_date() {
    let reg = yaml_only_registry();
    // Yes: 2026-05-21 is a Karton day.
    let yes = render_for_intent(WasteIntent::IsToday(Stream::Karton), day(2026, 5, 21), &reg);
    assert!(yes.starts_with("Yes, cardboard collection is today"), "got: {yes}");
    // No: 2026-05-20, next Karton is 2026-05-21.
    let no = render_for_intent(WasteIntent::IsToday(Stream::Karton), day(2026, 5, 20), &reg);
    assert!(no.starts_with("No, cardboard is next on"), "got: {no}");
    assert!(no.contains("21st"), "got: {no}");
}

// spec: waste-collection-schedule/yes-no-is-cardboard-tomorrow
#[test]
fn is_tomorrow_yes_and_no_with_next_date() {
    let reg = yaml_only_registry();
    let yes = render_for_intent(WasteIntent::IsTomorrow(Stream::Karton), day(2026, 5, 20), &reg);
    assert_eq!(yes, "Yes, cardboard collection is tomorrow, Thursday the 21st.");
    // 2026-05-23: next Karton is 2026-07-02, not tomorrow.
    let no = render_for_intent(WasteIntent::IsTomorrow(Stream::Karton), day(2026, 5, 23), &reg);
    assert!(no.starts_with("No, cardboard is next on"), "got: {no}");
    assert!(no.contains("2nd of July"), "got: {no}");
}

// spec: waste-collection-schedule/next-collection-with-no-stream-specified-municipal-wins
#[tokio::test(flavor = "multi_thread")]
async fn next_any_municipal_wins_names_stream_and_date() {
    // 2026-05-18 (Mon): Kehricht Tue 19th is soonest; Mr. Green is
    // later (30th) so the municipal stream wins.
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![day(2026, 5, 30)]));
    let prose = render_for_intent(WasteIntent::NextAny, day(2026, 5, 18), &reg);
    assert!(prose.starts_with("The next collection is refuse"), "got: {prose}");
    assert!(prose.contains("19th"), "got: {prose}");
    assert!(!prose.contains("Mr. Green"), "got: {prose}");
}

// spec: waste-collection-schedule/count-month-works-for-municipal-streams-too
#[test]
fn count_month_municipal_states_one_and_names_date() {
    // July 2026 has one Karton date: 2026-07-02.
    let reg = yaml_only_registry();
    let prose =
        render_for_intent(WasteIntent::CountInMonth(Stream::Karton), day(2026, 7, 1), &reg);
    assert!(
        prose.starts_with("There is 1 cardboard pickup this month: "),
        "got: {prose}"
    );
    assert!(prose.contains("2nd"), "got: {prose}");
}
