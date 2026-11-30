//! CourtesySkill — "thank you", "thanks jarvis", "cheers".
//!
//! Deterministic regex-claim-only pre-claim that terminates a courtesy turn
//! BEFORE the LLM aggregator. Without it the turn falls through every skill,
//! the aggregator picks no tool, and the user hears the no-route apology a
//! few seconds after saying thank you
//! (`.scratch/archive/courtesy-phrase-turns/01-thank-you-turns-get-an-error.md`).
//!
//! The outcome is terminal and SILENT: `confirmation: None` ("speak
//! nothing"), `follow_up: None` (no window opened), and the `/listen`
//! handler stamps `outcome=courtesy` on the `orch.recv` span so the turn
//! audit can count courtesy turns instead of inferring them from text.

use async_trait::async_trait;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use serde_json::json;

use super::OrchestratorContext;
use crate::courtesy::is_courtesy_phrase;

/// The tool name on a courtesy outcome. The `/listen` Ok branch keys the
/// span's `outcome` attribute off this, and `tools/turn_audit` keys its
/// `non_command` classification off that attribute.
pub const COURTESY_TOOL: &str = "courtesy";

pub struct CourtesySkill;

impl CourtesySkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CourtesySkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Regex-claim-only; not picker-advertised; no aggregator slot — a courtesy
/// turn must never reach an LLM. No `before` constraints: the closed phrase
/// set is exact-match, so it cannot shadow any other skill's claim.
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: None,
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for CourtesySkill {
    fn id(&self) -> &'static str {
        "courtesy"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        // Regex-claim-only skill: claim() / dispatch() are the entry points.
        None
    }

    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        if is_courtesy_phrase(&utt.text) {
            Some(Claim::empty().model_free())
        } else {
            None
        }
    }

    async fn dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        Ok(SkillOutcome {
            reply_text: None,
            via: IntentVia::Regex,
            tool: Some(COURTESY_TOOL.to_string()),
            result: json!({ "state": "courtesy" }),
            // "Speak nothing" — a courtesy turn is acknowledged by silence.
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: Some("courtesy"),
            follow_up: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_is_regex_claim_only_and_never_reaches_the_aggregator() {
        let skill = CourtesySkill::new();
        let m = skill.manifest();
        assert!(m.claims_via_regex);
        assert!(!m.picker_advertised);
        assert!(m.aggregator_order.is_none());
        assert!(m.before.is_empty());
    }

    #[test]
    fn skill_id_is_courtesy() {
        assert_eq!(CourtesySkill::new().id(), "courtesy");
    }
}
