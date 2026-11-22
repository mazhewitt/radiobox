//! Voice-help skill (`voice-help` capability) — the retrieval-only core.
//!
//! Gemma's only job is selecting `help(topic, subtopic)` from the
//! aggregator union; everything spoken comes verbatim from the authored
//! content in [`radiobox_common::help_topics`]. No regex claim, not
//! picker-advertised — help questions reach this tool exclusively through
//! the LLM aggregator, which is the exact configuration the 01 spike's
//! Mode A eval validated (zero turn-stealing).
//!
//! The [`HelpCatalog`] is assembled at boot from each registered skill's
//! `help_fragment()` (same seam as the prompt fragments), so the help
//! surface structurally cannot describe a skill that isn't registered.

use async_trait::async_trait;
use radiobox_common::help_topics::{self, HelpTopic};
use radiobox_common::skill_prompts::{help_tool, HELP_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    Confirmation, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome,
    Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use serde_json::{json, Value};
use std::sync::Arc;

use super::{BoxedSkill, OrchestratorContext};

/// Registry-assembled help topic set. Built once at boot from the skills
/// registered ahead of `HelpSkill`; read-only afterwards.
pub struct HelpCatalog {
    topics: Vec<&'static HelpTopic>,
}

impl HelpCatalog {
    pub fn from_skills(skills: &[BoxedSkill]) -> Self {
        Self {
            topics: skills.iter().filter_map(|s| s.help_fragment()).collect(),
        }
    }

    pub fn topics(&self) -> &[&'static HelpTopic] {
        &self.topics
    }

    pub fn topic(&self, id: &str) -> Option<&'static HelpTopic> {
        self.topics.iter().copied().find(|t| t.id == id)
    }
}

/// The answer ladder: exact subtopic → topic basics (nearest-subtopic
/// fallback) → category overview. Never apologises once `help` has fired.
/// Returns the spoken text plus the `(topic, subtopic)` that actually
/// answered, for the activation record.
fn select_help_text(
    catalog: &HelpCatalog,
    topic: Option<&str>,
    subtopic: Option<&str>,
) -> (&'static str, Option<&'static str>, Option<&'static str>) {
    match topic.and_then(|t| catalog.topic(t)) {
        Some(t) => match subtopic.and_then(|s| t.subtopic(s)) {
            Some(sub) => (sub.spoken, Some(t.id), Some(sub.id)),
            None => {
                let basics = t.basics();
                (basics.spoken, Some(t.id), Some(basics.id))
            }
        },
        None => (help_topics::OVERVIEW, None, None),
    }
}

/// Dispatch a resolved `help` command: pure lookup + spoken confirmation.
/// No resolver call, no second LLM call.
pub(super) async fn dispatch_help(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let ResolvedPlayable::Help { topic, subtopic } = &resolved.playable else {
        return Err(SkillFailure::new(
            SkillFailureKind::Internal,
            "dispatch_help called with a non-help playable",
        ));
    };
    let (spoken, answered_topic, answered_subtopic) = select_help_text(
        &ctx.state.help_catalog,
        topic.as_deref(),
        subtopic.as_deref(),
    );
    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("help".to_string()),
        result: json!({
            "command": "help",
            "topic": answered_topic,
            "subtopic": answered_subtopic,
            "spoken": spoken,
        }),
        confirmation: Some(Confirmation::text(spoken)),
        activation_args: json!({
            "topic": topic,
            "subtopic": subtopic,
            "answered_topic": answered_topic,
            "answered_subtopic": answered_subtopic,
        }),
        attributed_skill: Some("help"),
        follow_up: None,
    })
}

pub struct HelpSkill {
    catalog: Arc<HelpCatalog>,
}

impl HelpSkill {
    pub fn new(catalog: Arc<HelpCatalog>) -> Self {
        Self { catalog }
    }
}

/// Aggregator-only: no regex claim, never picker-advertised (spec:
/// "Help tool joins the aggregator union without stealing action turns").
/// Slot 11 — after `control_lights` at 10; on hosts without lights the
/// gap is harmless (the order values only sort).
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: false,
    aggregator_order: Some(11),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for HelpSkill {
    fn id(&self) -> &'static str {
        "help"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "explain what the assistant can do and how to use a feature"
    }

    /// Never claims — help questions route through the aggregator only.
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(HELP_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        vec![help_tool(self.catalog.topics())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::{MathsSkill, TimerSkill, WeatherSkill};

    fn fixture_catalog() -> HelpCatalog {
        let skills: Vec<BoxedSkill> = vec![
            Box::new(TimerSkill::new()),
            Box::new(WeatherSkill::new()),
            Box::new(MathsSkill::new()),
        ];
        HelpCatalog::from_skills(&skills)
    }

    /// Spec: "Help topics are assembled from registered skills" — exactly
    /// the registered skills' topics, nothing else.
    // spec: voice-help/help-topics-are-assembled-from-registered-skills
    #[test]
    fn catalog_contains_exactly_the_registered_skills_topics() {
        let catalog = fixture_catalog();
        let ids: Vec<&str> = catalog.topics().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec!["timers", "weather", "maths"]);
        assert!(
            catalog.topic("shopping").is_none(),
            "shopping-list skill \
                 was not registered, so its topic must not exist"
        );
    }

    /// Ladder rung 1 — exact subtopic answer, spoken verbatim.
    #[test]
    fn exact_subtopic_selects_the_authored_text() {
        let catalog = fixture_catalog();
        let (spoken, topic, subtopic) =
            select_help_text(&catalog, Some("timers"), Some("multiple"));
        assert_eq!(
            spoken,
            help_topics::TIMERS.subtopic("multiple").unwrap().spoken
        );
        assert_eq!((topic, subtopic), (Some("timers"), Some("multiple")));
    }

    /// Ladder rung 2a — topic without subtopic answers basics.
    // spec: voice-help/topic-only-question-gets-the-topic-s-basics-answer
    #[test]
    fn topic_only_selects_basics() {
        let catalog = fixture_catalog();
        let (spoken, topic, subtopic) = select_help_text(&catalog, Some("timers"), None);
        assert_eq!(
            spoken,
            help_topics::TIMERS.subtopic("basics").unwrap().spoken
        );
        assert_eq!((topic, subtopic), (Some("timers"), Some("basics")));
    }

    /// Ladder rung 2b — unknown subtopic falls back to basics, never
    /// apologises (spec: "Unknown or unmatched subtopic falls back to
    /// nearest subtopic").
    // spec: voice-help/unknown-or-unmatched-subtopic-falls-back-to-nearest-subtopic
    #[test]
    fn unknown_subtopic_falls_back_to_basics() {
        let catalog = fixture_catalog();
        let (spoken, _, subtopic) = select_help_text(&catalog, Some("timers"), Some("labels"));
        assert_eq!(
            spoken,
            help_topics::TIMERS.subtopic("basics").unwrap().spoken
        );
        assert_eq!(subtopic, Some("basics"));
    }

    /// Ladder rung 3 — no topic (bare "what can you do?") and unknown
    /// topic both speak the category overview.
    // spec: voice-help/what-can-you-do-speaks-the-overview
    #[test]
    fn missing_or_unknown_topic_speaks_the_overview() {
        let catalog = fixture_catalog();
        let (spoken, topic, _) = select_help_text(&catalog, None, None);
        assert_eq!(spoken, help_topics::OVERVIEW);
        assert_eq!(topic, None);
        let (spoken, _, _) = select_help_text(&catalog, Some("teleportation"), None);
        assert_eq!(spoken, help_topics::OVERVIEW);
    }

    /// The tool schema's closed topic enum mirrors the catalog exactly.
    #[test]
    fn tool_schema_topic_enum_matches_catalog() {
        let catalog = Arc::new(fixture_catalog());
        let skill = HelpSkill::new(catalog.clone());
        let tools = skill.tool_subset();
        assert_eq!(tools.len(), 1);
        let enum_ids: Vec<&str> = tools[0]["function"]["parameters"]["properties"]["topic"]["enum"]
            .as_array()
            .expect("topic enum")
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let catalog_ids: Vec<&str> = catalog.topics().iter().map(|t| t.id).collect();
        assert_eq!(enum_ids, catalog_ids);
    }
}
