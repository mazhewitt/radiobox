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
mod family_phrase_answer_tests;
#[cfg(test)]
mod family_phrase_tests;
mod format;
mod intent;
#[cfg(test)]
mod intent_tests;
#[cfg(test)]
mod mr_green_render_tests;
mod next_any;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod tests_common;
mod vocab;
#[cfg(test)]
mod waste_collection_reply_dates_tests;
#[cfg(test)]
mod year_rollover_render_tests;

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
        Some(Claim::empty().with_diagnostic("waste-collection").model_free())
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
    use super::*;

    #[test]
    fn skill_id_is_waste_collection() {
        assert_eq!(WasteCollectionSkill::new().id(), "waste-collection");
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
