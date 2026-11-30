//! ReclaimSpeakerSkill — "take back the kitchen speaker", "reclaim the kitchen
//! speaker", "reset the kitchen speaker".
//!
//! Regex-claim-only skill. Calls the shared `reclaim_kitchen_device` helper
//! from `skills::spotify` and speaks:
//!   - Success: "OK — the kitchen speaker is back."
//!   - Failure: "The kitchen speaker isn't online for Spotify."
//!
//! The claim regex requires BOTH a reclaim-verb AND the "kitchen speaker"
//! object so it cannot steal utterances from zone, light-control, or volume
//! skills.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_voice::skill::{
    Claim, Confirmation, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest,
    SkillOutcome, Utterance,
};
use regex::Regex;
use serde_json::json;

use super::OrchestratorContext;
use crate::confirmation::speak_error;
use crate::skills::spotify::recovery::reclaim_kitchen_device;

// Single source of truth for the offline error: alias the Spotify skill's
// const so the two reclaim entry points (auto-reclaim on a failed play, this
// voice command) can never drift to different spoken text for the same
// condition. (Was a duplicated literal — see critic W2.)
const KITCHEN_SPEAKER_OFFLINE: &str = crate::skills::spotify::failure::SPOTIFY_SPEAKER_OFFLINE;
const KITCHEN_SPEAKER_RECLAIMED: &str = "OK — the kitchen speaker is back.";

static RECLAIM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(take back|reclaim|reset|get back|take over)\b.*\bkitchen speaker\b")
        .expect("compile reclaim speaker regex")
});

pub struct ReclaimSpeakerSkill;

impl ReclaimSpeakerSkill {
    pub fn new() -> Self {
        Self
    }

    fn matches(utt: &Utterance) -> bool {
        RECLAIM_RE.is_match(utt.text.trim())
    }
}

impl Default for ReclaimSpeakerSkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Regex-claim-only; not picker-advertised; no aggregator slot (pure
/// regex claim, no LLM path). Registered after SpotifySkill so "reclaim"
/// doesn't shadow any existing Spotify keyword claim, but before
/// stop-everything to stay in the main claim phase.
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: None,
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for ReclaimSpeakerSkill {
    fn id(&self) -> &'static str {
        "reclaim-speaker"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        // Regex-claim-only skill: try_dispatch is never the entry point.
        // claim() / dispatch() are overridden below.
        None
    }

    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        if Self::matches(utt) {
            Some(Claim::empty().model_free())
        } else {
            None
        }
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        _utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        dispatch_reclaim(ctx).await
    }
}

/// Pure helper: maps the boolean outcome of a reclaim attempt to the
/// text+success pair. Unit-testable without an OrchestratorContext.
#[cfg(test)]
pub(crate) fn reclaim_response(reclaimed: bool) -> (&'static str, bool) {
    if reclaimed {
        (KITCHEN_SPEAKER_RECLAIMED, true)
    } else {
        (KITCHEN_SPEAKER_OFFLINE, false)
    }
}

async fn dispatch_reclaim(ctx: &OrchestratorContext) -> Result<SkillOutcome, SkillFailure> {
    let device = reclaim_kitchen_device(ctx).await;
    if let Some(dev) = device {
        Ok(SkillOutcome {
            reply_text: None,
            via: IntentVia::Regex,
            tool: Some("reclaim_speaker".to_string()),
            result: json!({
                "command": "reclaim_speaker",
                "state": "reclaimed",
                "device_id": dev.id,
            }),
            confirmation: Some(Confirmation::text(KITCHEN_SPEAKER_RECLAIMED)),
            activation_args: json!({ "device_id": dev.id }),
            attributed_skill: Some("reclaim-speaker"),
            follow_up: None,
        })
    } else {
        // Speak the offline error ourselves then return a silent failure
        // (same pattern as spotify.rs's speak_silent_failure).
        let mut failure =
            SkillFailure::new(SkillFailureKind::ResolveFailed, "reclaim_speaker_offline")
                .with_tool("reclaim_speaker");
        if let Some(diag) = speak_error(&ctx.state, KITCHEN_SPEAKER_OFFLINE).await {
            if let Ok(value) = serde_json::to_value(&diag) {
                failure = failure.with_existing_error_tts(value);
            }
        }
        Err(failure.silent())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(text: &str) -> bool {
        ReclaimSpeakerSkill::matches(&Utterance::text(text))
    }

    // ── Positive claim tests ──────────────────────────────────────────────

    #[test]
    fn reclaim_verb_plus_kitchen_speaker_matches() {
        assert!(claims("reclaim the kitchen speaker"));
        assert!(claims("take back the kitchen speaker"));
        assert!(claims("reset the kitchen speaker"));
        assert!(claims("get back the kitchen speaker"));
        assert!(claims("take over the kitchen speaker"));
    }

    #[test]
    fn case_insensitive_match() {
        assert!(claims("Reclaim The Kitchen Speaker"));
        assert!(claims("TAKE BACK THE KITCHEN SPEAKER"));
    }

    // ── Negative claim tests (must NOT steal these) ───────────────────────

    #[test]
    fn does_not_claim_light_utterances() {
        assert!(!claims("set the kitchen lights to blue"));
        assert!(!claims("turn on the kitchen lights"));
        assert!(!claims("dim the kitchen lights"));
    }

    #[test]
    fn does_not_claim_volume_utterances() {
        assert!(!claims("turn up the volume"));
        assert!(!claims("turn down the volume in the kitchen"));
    }

    #[test]
    fn does_not_claim_zone_switch_utterances() {
        assert!(!claims("switch to the kitchen zone"));
        assert!(!claims("play in the kitchen"));
    }

    #[test]
    fn does_not_claim_now_playing_utterances() {
        assert!(!claims("what's playing"));
        assert!(!claims("what's on"));
    }

    #[test]
    fn does_not_claim_play_utterances() {
        assert!(!claims("play spotify"));
        assert!(!claims("play radio 4 in the kitchen"));
    }

    #[test]
    fn does_not_claim_bare_kitchen_speaker_without_verb() {
        assert!(!claims("kitchen speaker"));
        assert!(!claims("the kitchen speaker is broken"));
    }

    #[test]
    fn does_not_claim_reclaim_verb_without_kitchen_speaker() {
        assert!(!claims("reclaim the living room speaker"));
        assert!(!claims("reset the device"));
    }

    // ── Pure function unit tests ──────────────────────────────────────────

    #[test]
    fn reclaim_response_true_returns_confirmation_text() {
        let (text, success) = reclaim_response(true);
        assert_eq!(text, "OK — the kitchen speaker is back.");
        assert!(success);
    }

    #[test]
    fn reclaim_response_false_returns_offline_text() {
        let (text, success) = reclaim_response(false);
        assert_eq!(text, "The kitchen speaker isn't online for Spotify.");
        assert!(!success);
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(ReclaimSpeakerSkill::new().id(), "reclaim-speaker");
    }

    #[test]
    fn manifest_is_regex_claim_only() {
        let skill = ReclaimSpeakerSkill::new();
        let m = skill.manifest();
        assert!(m.claims_via_regex);
        assert!(!m.picker_advertised);
        assert!(m.aggregator_order.is_none());
    }
}
