//! Year-rollover tests for the municipal loader: the year is chosen
//! from the `today` each question carries, and a stream with no date
//! left in that year continues into the next embedded year's schedule.

use std::sync::Arc;

use chrono::NaiveDate;

use super::*;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

/// Exactly 2026 + 2027, independent of what else gets embedded later.
pub(crate) fn years_2026_2027() -> WasteScheduleSet {
    WasteScheduleSet::from_schedules([2026, 2027].into_iter().filter_map(load_for_year).map(Arc::new))
}

/// A synthetic schedule for `year`: Kehricht every Tue/Fri, nothing skipped.
fn synthetic(year: i32) -> Arc<WasteSchedule> {
    let mut s = load_for_year(2026).unwrap();
    s.year = year;
    s.kehricht.skipped.clear();
    Arc::new(s)
}

fn embedded_loader() -> EmbeddedYamlLoader {
    EmbeddedYamlLoader::from_set(WasteScheduleSet::embedded())
}

fn first(stream: Stream, today: NaiveDate) -> NaiveDate {
    embedded_loader().dates(stream, today).unwrap_or_else(|e| panic!("{stream:?} on {today}: {e:?}"))[0]
}

#[test]
fn every_embedded_year_loads() {
    let set = WasteScheduleSet::embedded();
    assert!(set.get(2026).is_some(), "2026 embedded");
    assert!(set.get(2027).is_some(), "2027 embedded");
    assert!(load_for_year(2027).is_some());
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/next-karton-after-the-last-date-of-the-year
#[test]
fn karton_after_last_2026_date_rolls_into_2027() {
    assert_eq!(first(Stream::Karton, d(2026, 12, 4)), d(2027, 1, 14));
}

#[test]
fn papier_after_last_2026_date_rolls_into_2027() {
    assert_eq!(first(Stream::Papier, d(2026, 12, 11)), d(2027, 1, 21));
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/refuse-across-new-year-skips-the-new-year-holiday
#[test]
fn kehricht_across_new_year_skips_neujahr() {
    // 2026-12-29 is the last 2026 Tuesday; Friday 2027-01-01 is skipped.
    assert_eq!(first(Stream::Kehricht, d(2026, 12, 30)), d(2027, 1, 5));
}

#[test]
fn gruengut_after_last_2026_winter_date_rolls_into_2027() {
    assert_eq!(first(Stream::Gruengut, d(2026, 12, 24)), d(2027, 1, 6));
}

#[test]
fn rolled_dates_never_apply_next_years_rules_to_this_year() {
    // 2026-12-29 (Tue) is a 2026 Kehricht day; the 2027 file must not
    // contribute any 2026 dates (duplicates) to the list.
    let got = embedded_loader().dates(Stream::Kehricht, d(2026, 12, 29)).unwrap();
    assert_eq!(&got[..2], &[d(2026, 12, 29), d(2027, 1, 5)]);
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/year-chosen-when-the-question-is-asked
#[test]
fn loader_built_in_december_answers_january_questions() {
    // Built the way server.rs builds it, at a December boot.
    let loader = EmbeddedYamlLoader::at_boot(d(2026, 12, 15));
    // Asked on Monday 2027-01-04 without being rebuilt.
    assert_eq!(loader.dates(Stream::Kehricht, d(2027, 1, 4)).unwrap()[0], d(2027, 1, 5));
    assert_eq!(loader.dates(Stream::Karton, d(2027, 1, 4)).unwrap()[0], d(2027, 1, 14));
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/no-next-year-file-still-gives-the-freshness-failure
#[test]
fn late_2027_without_2028_file_is_still_exhausted() {
    let err = EmbeddedYamlLoader::from_set(years_2026_2027()).dates(Stream::Karton, d(2027, 12, 28)).unwrap_err();
    assert_eq!(
        err,
        LoadError::YamlExhausted { stream: Stream::Karton, last_date: Some(d(2027, 12, 9)) }
    );
}

#[test]
fn year_without_any_schedule_is_yaml_missing() {
    assert_eq!(embedded_loader().dates(Stream::Karton, d(2025, 6, 1)), Err(LoadError::YamlMissing));
}

#[test]
fn boot_warns_when_current_year_missing() {
    let set = WasteScheduleSet::embedded();
    assert_eq!(missing_years_at_boot(&set, d(2099, 3, 1)), vec![2099]);
    assert!(missing_years_at_boot(&set, d(2026, 6, 1)).is_empty());
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/next-year-s-yaml-missing-late-in-the-year
#[test]
fn boot_warns_in_november_and_december_when_next_year_missing() {
    let set = years_2026_2027();
    assert!(missing_years_at_boot(&set, d(2026, 11, 2)).is_empty(), "2027 is embedded");
    assert!(missing_years_at_boot(&set, d(2027, 10, 31)).is_empty(), "too early to nag");
    assert_eq!(missing_years_at_boot(&set, d(2027, 11, 1)), vec![2028]);
    assert_eq!(missing_years_at_boot(&set, d(2027, 12, 31)), vec![2028]);
}

#[test]
fn year_is_chosen_per_question_not_at_boot() {
    // Three years: a loader that captured its year at a 2030 boot could
    // reach 2031 by roll-over, but never 2032.
    let set = WasteScheduleSet::from_schedules([2030, 2031, 2032].map(synthetic));
    let loader = EmbeddedYamlLoader::booted(set, d(2030, 12, 15));
    // Tue 2032-03-02.
    assert_eq!(loader.dates(Stream::Kehricht, d(2032, 3, 2)).unwrap()[0], d(2032, 3, 2));
}

#[test]
fn more_than_a_year_past_the_last_file_is_yaml_missing() {
    // Files to 2027, asked in 2029: "no waste calendar for 2029", not
    // "needs updating for 2028" (a year already past).
    let loader = EmbeddedYamlLoader::from_set(years_2026_2027());
    assert_eq!(loader.dates(Stream::Karton, d(2029, 3, 1)), Err(LoadError::YamlMissing));
    // Exactly one year past still names the last date (spec: Karton — past end of year).
    let err = loader.dates(Stream::Karton, d(2028, 1, 5)).unwrap_err();
    assert_eq!(err, LoadError::YamlExhausted { stream: Stream::Karton, last_date: Some(d(2027, 12, 9)) });
}
