//! `WasteCollectionSkill` — household waste-collection lookup for the
//! Küsnacht municipal calendar.
//!
//! Closed-vocab regex-claim skill: the utterance shape is bounded
//! ("when's the next <stream>?", "is <stream> tomorrow?", "what's the
//! next collection?"). No LLM in the runtime path — two spikes
//! established gemma4:e4b cannot be trusted for calendar arithmetic on
//! this data, so the regex hands off directly to the deterministic
//! resolver in [`crate::waste_schedule`].
//!
//! Picker-advertised + aggregator-registered. The aggregator tool
//! (`waste_collection_query`) is the safety net for ASR-degraded turns
//! where the regex couldn't latch onto a stream noun.

use async_trait::async_trait;
use radiobox_common::skill_prompts::{waste_collection_tools, WASTE_COLLECTION_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use serde_json::Value;

use super::OrchestratorContext;

mod date_phrase;
pub(crate) mod dispatch;
#[cfg(test)]
mod family_phrase_tests;
mod format;
mod intent;
#[cfg(test)]
mod intent_tests;
mod next_any;
mod vocab;

use dispatch::{dispatch_intent, dispatch_waste_resolved, render_unknown_stream, via_from_claim};
use intent::parse_intent;

pub struct WasteCollectionSkill;

impl WasteCollectionSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WasteCollectionSkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Aggregator tail — after `maths` (which is 8). Picker-advertised so
/// ASR-degraded turns fall through to the aggregator union as a safety
/// net (per `feedback_picker_as_overlay_not_replacement`).
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: true,
    aggregator_order: Some(9),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for WasteCollectionSkill {
    fn id(&self) -> &'static str {
        "waste-collection"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "household waste-collection schedule — cardboard, paper, refuse, green waste, Christmas \
         tree, leaves, Mr. Green private pickup"
    }

    /// Legacy seam — kept `None` so the aggregator retains the
    /// `waste_collection_query` tool for ASR-degraded turns.
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    /// Cheap regex probe. Per the routing spec: no LLM, no I/O, fully
    /// deterministic. Returns `Some` only when the utterance contains
    /// both a waste-shape verb and a recognised stream token (or is the
    /// stream-less "next collection" shape).
    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        let _intent = parse_intent(&utt.text)?;
        Some(Claim::empty().with_diagnostic("waste-collection"))
    }

    /// Three dispatch paths:
    /// 1. Regex-claimed: a `Claim::empty()` is handed back; re-parse
    ///    the utterance, look up the date, render the appropriate
    ///    template (via=Regex).
    /// 2. Picker-routed (no claim was stashed): try the same regex
    ///    parse; if it misses, return an "unknown stream" reply rather
    ///    than calling an LLM. The picker is the routing mechanism, so
    ///    activations attribute via=Llm.
    /// 3. Aggregator-routed (claim carries a `ResolvedPlayable::
    ///    WasteCollectionQuery`): trust the tool's `stream` arg.
    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        mut claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        if let Some(resolved) = claim.stored_resolved.take() {
            return dispatch_waste_resolved(ctx, &resolved, IntentVia::Llm).await;
        }
        let via = via_from_claim(&claim);
        match parse_intent(&utt.text) {
            Some(intent) => dispatch_intent(ctx, intent, via).await,
            None => render_unknown_stream(ctx, via).await,
        }
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(WASTE_COLLECTION_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        waste_collection_tools()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::{NaiveDate, Weekday};

    use super::format::{render_for_intent, MR_GREEN_NETWORK_PROSE};
    use super::intent::WasteIntent;
    use super::*;
    use crate::skills::mr_green_loader::{
        test_doubles::FakeMrGreenClient, MrGreenApiLoader, MrGreenClient,
    };
    use crate::waste_schedule::{
        EmbeddedYamlLoader, LoadError, Stream, StreamLoaderRegistry, WasteSchedule,
    };

    fn schedule() -> WasteSchedule {
        crate::waste_schedule::load_for_year(2026).expect("2026 schedule embedded")
    }

    /// YAML-only registry — Mr. Green queries return YamlMissing,
    /// which the render layer treats as the network-failure message
    /// for Mr. Green-specific intents.
    fn yaml_only_registry() -> StreamLoaderRegistry {
        StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::new(Some(
            Arc::new(schedule()),
        ))))
    }

    /// Registry with a configurable Mr. Green client attached.
    fn registry_with_mr_green<C: MrGreenClient + 'static>(client: C) -> StreamLoaderRegistry {
        StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::new(Some(
            Arc::new(schedule()),
        ))))
        .with_mr_green(Box::new(MrGreenApiLoader::new(client)))
    }

    // ── Reply templates (Task 6.2 snapshot equivalents) ──

    #[test]
    fn renders_specific_stream_future_date() {
        let reg = yaml_only_registry();
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
        // 2026-07-02 is a Thursday, more than 7 days out — no "next" prefix.
        assert!(prose.contains("Cardboard collection is Thursday"));
        assert!(prose.contains("the 2nd of July"));
    }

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

    #[test]
    fn skill_id_is_waste_collection() {
        assert_eq!(WasteCollectionSkill::new().id(), "waste-collection");
    }

    // ── Count-month rendering shapes (task 4.3, 4.4) ──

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

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_mr_green_network_failure_specific_query() {
        // Spec scenario "Mr. Green — network timeout": the reply names
        // no date and uses the brand-specific failure message.
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
        let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
        assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_mr_green_bad_status_uses_same_failure_message() {
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::BadStatus(500)));
        let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
        assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
    }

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

    #[test]
    fn waste_scoped_tool_list_is_exactly_waste_collection_query() {
        let tools = waste_collection_tools();
        let names: Vec<String> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        assert_eq!(names, vec!["waste_collection_query".to_string()]);
        let serialised = serde_json::to_string(&tools).expect("serialise");
        for forbidden in [
            "play_live_radio",
            "play_audio",
            "search_bbc_sounds",
            "playback_control",
            "now_playing",
            "start_timer",
            "weather_query",
            "calculate",
            "convert",
        ] {
            assert!(
                !serialised.contains(forbidden),
                "waste scoped tool list leaked tool name `{forbidden}`"
            );
        }
    }
}
