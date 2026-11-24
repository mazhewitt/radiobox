//! Family-phrase end-to-end tests for the waste-collection skill: each
//! spec phrasing is parsed to its stream and the resolved intent is
//! rendered into the spoken answer against a fixed `today`.

use chrono::NaiveDate;

use super::format::render_for_intent;
use super::intent::{parse_intent, WasteIntent};
use super::tests_common::{registry_with_mr_green, yaml_only_registry};
use crate::skills::mr_green_loader::test_doubles::FakeMrGreenClient;
use crate::waste_schedule::Stream;

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

// spec: waste-collection-schedule/english-phrasing
#[test]
fn english_cardboard_phrase_resolves_karton_and_answers() {
    let intent = parse_intent("when is the next cardboard collection?");
    assert_eq!(intent, Some(WasteIntent::Next(Stream::Karton)));
    let prose = render_for_intent(intent.unwrap(), day(2026, 5, 23), &yaml_only_registry());
    assert!(prose.contains("Cardboard collection is Thursday"), "got: {prose}");
    assert!(prose.contains("the 2nd of July"), "got: {prose}");
}

// spec: waste-collection-schedule/german-phrasing
#[test]
fn german_kartonsammlung_phrase_resolves_karton_and_answers() {
    let intent = parse_intent("wann ist die nächste Kartonsammlung?");
    assert_eq!(intent, Some(WasteIntent::Next(Stream::Karton)));
    let prose = render_for_intent(intent.unwrap(), day(2026, 5, 23), &yaml_only_registry());
    assert!(prose.contains("Cardboard collection is Thursday"), "got: {prose}");
    assert!(prose.contains("the 2nd of July"), "got: {prose}");
}

// spec: waste-collection-schedule/slang-colloquial-phrasing
#[test]
fn slang_bin_day_phrase_resolves_kehricht_and_answers() {
    let intent = parse_intent("when's the next bin day?");
    assert_eq!(intent, Some(WasteIntent::Next(Stream::Kehricht)));
    // 2026-05-20 is a Wednesday; the next Kehricht is Friday the 22nd.
    let prose = render_for_intent(intent.unwrap(), day(2026, 5, 20), &yaml_only_registry());
    assert!(prose.contains("Friday"), "got: {prose}");
    assert!(prose.contains("22nd"), "got: {prose}");
}

// spec: waste-collection-schedule/mr-green-de-phrasing
#[tokio::test(flavor = "multi_thread")]
async fn mr_green_german_abholung_phrase_resolves_mr_green_and_answers() {
    let intent = parse_intent("wann ist die nächste Mr Green Abholung?");
    assert_eq!(intent, Some(WasteIntent::Next(Stream::MrGreen)));
    let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
        day(2026, 5, 30),
        day(2026, 6, 8),
    ]));
    let prose = render_for_intent(intent.unwrap(), day(2026, 5, 23), &reg);
    assert!(prose.starts_with("Mr. Green collection is"), "got: {prose}");
    assert!(prose.contains("Saturday"), "got: {prose}");
    assert!(prose.contains("30th"), "got: {prose}");
}
