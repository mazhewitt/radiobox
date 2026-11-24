//! Mr. Green rendering tests for the waste-collection skill: count-month
//! shapes, the brand-specific failure prose, and the cross-stream
//! failure isolation. Moved verbatim from the single-file skill's
//! `mod tests`.

use chrono::{NaiveDate, Weekday};

use super::format::{render_for_intent, MR_GREEN_NETWORK_PROSE};
use super::intent::WasteIntent;
use super::tests_common::{registry_with_mr_green, yaml_only_registry};
use crate::skills::mr_green_loader::{test_doubles::FakeMrGreenClient, MrGreenApiLoader};
use crate::waste_schedule::{EmbeddedYamlLoader, LoadError, Stream, StreamLoaderRegistry};

// ── Count-month rendering shapes (task 4.3, 4.4) ──

// spec: waste-collection-schedule/count-month-mr-green-with-multiple-dates-in-current-month
#[tokio::test(flavor = "multi_thread")]
async fn renders_count_month_single_for_mr_green() {
    // One Mr. Green date in current month → "There is 1 ...".
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
        NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
    assert!(
        prose.starts_with("There is 1 Mr. Green pickup this month"),
        "got: {prose}"
    );
    assert!(prose.contains("Saturday"), "got: {prose}");
    assert!(prose.contains("30th"), "got: {prose}");
}

#[tokio::test(flavor = "multi_thread")]
async fn renders_count_month_multi_for_mr_green() {
    // Two May dates.
    let today = NaiveDate::from_ymd_opt(2026, 5, 14).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 5, 16).unwrap(),
        NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
        NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
    assert!(
        prose.starts_with("There are 2 Mr. Green pickups this month"),
        "got: {prose}"
    );
    assert!(prose.contains("16th"));
    assert!(prose.contains("30th"));
    assert!(
        prose.contains(" and "),
        "list must use ` and ` separator: {prose}"
    );
}

// spec: waste-collection-schedule/count-month-mr-green-with-zero-dates-in-current-month
#[tokio::test(flavor = "multi_thread")]
async fn renders_count_month_zero_for_mr_green() {
    // No more May dates.
    let today = NaiveDate::from_ymd_opt(2026, 5, 31).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
    assert_eq!(prose, "There are no more Mr. Green pickups this month.");
}

// spec: waste-collection-schedule/count-month-failure-isolation-for-mr-green
#[tokio::test(flavor = "multi_thread")]
async fn renders_count_month_failure_for_mr_green() {
    // Network failure is distinct from zero — user MUST hear the
    // brand-specific failure prose, never "no more pickups".
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
    let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
    assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
}

#[test]
fn renders_count_month_for_municipal_cardboard() {
    // Karton dates in 2026: 2026-07-02 is the next after 2026-05-23.
    // No karton in May 2026 from that date → 0 in current month.
    // Use a date in July to get 1.
    let today = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
    let reg = yaml_only_registry();
    let prose = render_for_intent(WasteIntent::CountInMonth(Stream::Karton), today, &reg);
    assert!(prose.contains("cardboard"), "got: {prose}");
    // 2026-07-02 is in July.
    assert!(prose.contains("2nd"), "got: {prose}");
}

// ── Mr. Green dispatch + failure isolation (tasks 3.4, 6.1, 6.2, 6.3, 8.1, 8.2) ──

#[tokio::test(flavor = "multi_thread")]
async fn renders_mr_green_next_with_live_dates() {
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
        NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
    assert!(prose.starts_with("Mr. Green collection is"), "got: {prose}");
    assert!(prose.contains("Saturday"), "got: {prose}");
    assert!(prose.contains("30th"), "got: {prose}");
}

// spec: waste-collection-schedule/yes-no-is-mr-green-day-on-monday
#[tokio::test(flavor = "multi_thread")]
async fn renders_mr_green_is_on_weekday_yes() {
    // Today is Monday 2026-05-25; next Saturday is 2026-05-30,
    // which IS in the fixture Mr. Green date list. Spec scenario:
    // "is Mr Green day on Saturday?" with a matching upcoming
    // Saturday → "yes" naming that Saturday's date.
    let today = NaiveDate::from_ymd_opt(2026, 5, 25).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
        NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
    ]));
    let prose = render_for_intent(
        WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Sat),
        today,
        &reg,
    );
    assert!(prose.starts_with("Yes"), "got: {prose}");
    assert!(prose.contains("Saturday"), "got: {prose}");
    assert!(prose.contains("30th"), "got: {prose}");
}

// spec: waste-collection-schedule/yes-no-is-mr-green-day-on-tuesday-with-no-match
#[tokio::test(flavor = "multi_thread")]
async fn renders_mr_green_is_on_weekday_no() {
    // Next Wednesday from 2026-05-23 is 2026-05-27; not a Mr. Green
    // date.
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
    ]));
    let prose = render_for_intent(
        WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Wed),
        today,
        &reg,
    );
    assert!(prose.starts_with("No"), "got: {prose}");
    assert!(prose.contains("30th"), "got: {prose}");
}

// spec: waste-collection-schedule/mr-green-network-timeout
#[tokio::test(flavor = "multi_thread")]
async fn renders_mr_green_network_failure_specific_query() {
    // Spec scenario "Mr. Green — network timeout": the reply names
    // no date and uses the brand-specific failure message.
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
    let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
    assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
}

// spec: waste-collection-schedule/mr-green-non-200-response
#[tokio::test(flavor = "multi_thread")]
async fn renders_mr_green_bad_status_uses_same_failure_message() {
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::BadStatus(500)));
    let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
    assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
}

// spec: waste-collection-schedule/failure-isolation-mr-green-down-does-not-break-cardboard-query
#[tokio::test(flavor = "multi_thread")]
async fn cardboard_unaffected_by_mr_green_failure() {
    // Spec scenario "Failure isolation": cardboard answers normally
    // when Mr. Green is unreachable.
    let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
    let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
    assert!(prose.starts_with("Cardboard collection"), "got: {prose}");
    assert!(!prose.contains("Mr. Green"), "got: {prose}");
}

#[tokio::test(flavor = "multi_thread")]
async fn next_any_appends_mr_green_failure_ack() {
    // Spec scenario "next_any — Mr. Green API failure with municipal
    // data available": names soonest municipal date and adds the
    // "couldn't check Mr. Green" ack.
    let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    // Soonest municipal on 2026-05-18 is Kehricht (Tue 2026-05-19).
    assert!(prose.contains("refuse"), "got: {prose}");
    assert!(prose.contains("Mr. Green"), "ack missing: {prose}");
}

#[tokio::test(flavor = "multi_thread")]
async fn next_any_picks_mr_green_when_soonest() {
    // Mr. Green 2026-05-19 is sooner than Karton 2026-07-02 and the
    // closest municipal (Kehricht Tue 2026-05-19). Today is 2026-05-18,
    // Kehricht next is 2026-05-19 same as Mr. Green. Municipal wins
    // tie per the `Some(m), Some(_)` arm. Tighten Mr. Green to
    // 2026-05-18 (today) to ensure Mr. Green wins.
    let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 5, 18).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    assert!(prose.contains("Mr. Green"), "got: {prose}");
    assert!(!prose.contains("couldn't check"), "got: {prose}");
}

#[tokio::test(flavor = "multi_thread")]
async fn next_any_yaml_missing_plus_mr_green_failure_uses_no_schedule_prose() {
    // Compound failure mode (covered by critic finding): no
    // embedded YAML for the current year AND Mr. Green is down.
    // The user MUST hear the no-calendar message PLUS the
    // Mr. Green ack — never a fabricated freshness date.
    let yaml_missing = EmbeddedYamlLoader::new(None);
    let reg = StreamLoaderRegistry::new(Box::new(yaml_missing)).with_mr_green(Box::new(
        MrGreenApiLoader::new(FakeMrGreenClient::with_error(LoadError::Network)),
    ));
    let today = NaiveDate::from_ymd_opt(2099, 6, 15).unwrap();
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    assert!(
        prose.contains("don't have a waste calendar"),
        "got: {prose}"
    );
    assert!(
        prose.contains("Mr. Green"),
        "Mr. Green ack missing: {prose}"
    );
    assert!(
        !prose.contains("collection dates after"),
        "must not fabricate a freshness date: {prose}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn next_any_yaml_exhausted_falls_through_to_mr_green() {
    // Spec scenario "next_any — all municipal streams exhausted but
    // Mr. Green is current": reply names the Mr. Green date and does
    // NOT emit the YAML-exhausted message.
    let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2027, 1, 10).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    assert!(prose.contains("Mr. Green"), "got: {prose}");
    assert!(!prose.contains("needs updating"), "got: {prose}");
}

// spec: waste-collection-schedule/next-collection-with-no-stream-specified-includes-mr-green
#[tokio::test(flavor = "multi_thread")]
async fn next_any_names_mr_green_and_its_date_when_soonest() {
    // No stream named; the soonest date across all streams is Mr.
    // Green's (today, ahead of Kehricht on Tue 2026-05-19). The reply
    // names Mr. Green and the date.
    let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2026, 5, 18).unwrap(),
        NaiveDate::from_ymd_opt(2026, 6, 1).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    assert_eq!(
        prose, "The next collection is Mr. Green, on today, Monday.",
        "got: {prose}"
    );
}

// spec: waste-collection-schedule/next-any-all-municipal-streams-exhausted-but-mr-green-is-current
#[tokio::test(flavor = "multi_thread")]
async fn next_any_all_municipal_exhausted_names_mr_green_date() {
    // Today (2027-01-05) is past every municipal date in the 2026
    // calendar; Mr. Green returns 2027-01-10. The reply names that
    // date, not the YAML-exhausted message.
    let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2027, 1, 10).unwrap(),
    ]));
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    assert_eq!(
        prose,
        "The next collection is Mr. Green, on next Sunday, the 10th of January.",
        "got: {prose}"
    );
    assert!(!prose.contains("needs updating"), "got: {prose}");
}

// spec: waste-collection-schedule/next-any-mr-green-api-failure-with-municipal-data-available
#[tokio::test(flavor = "multi_thread")]
async fn next_any_mr_green_failure_names_soonest_municipal_date_and_acks() {
    // Mr. Green API fails; the 2026 YAML has future municipal dates.
    // Soonest municipal on 2026-05-18 is Kehricht on Tue 2026-05-19.
    let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
    let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
    let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
    let expected = format!(
        "The next collection is {}, on tomorrow, Tuesday the 19th. \
         I couldn't check Mr. Green just now.",
        Stream::Kehricht.english()
    );
    assert_eq!(prose, expected, "got: {prose}");
}
