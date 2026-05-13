//! Skills router and the orchestrator-side `SkillContext`.
//!
//! The router walks a `Vec<Box<dyn Skill<OrchestratorContext>>>` in
//! registration order, calling `try_dispatch` on each. First `Some`
//! wins. If every skill returns `None`, the router invokes a designated
//! fallthrough skill — that skill is contracted to always produce a
//! result (typically by driving the LLM).
//!
//! This file holds only the trait-object plumbing and the concrete
//! `OrchestratorContext` that skills receive at dispatch time. Per-skill
//! bodies live in `skills/<name>.rs`.

use std::sync::Arc;

use radiobox_voice::skill::{Skill, SkillContext, SkillFailure, SkillOutcome, Utterance};

use crate::server::ServerState;

pub mod bbc;
pub mod llm_fallthrough;
pub mod now_playing;
pub mod playback_control;
pub mod shopping_list;
pub mod shared;
pub mod stop_everything;
pub mod timer;
pub mod weather;
pub use bbc::BbcSkill;
pub use llm_fallthrough::LlmFallthroughSkill;
pub use now_playing::NowPlayingSkill;
pub use playback_control::PlaybackControlSkill;
pub use shopping_list::ShoppingListSkill;
pub use llm_fallthrough::LlmAggregate;
pub use stop_everything::StopEverythingSkill;
pub use timer::TimerSkill;
pub use weather::WeatherSkill;

/// Build the default `LlmAggregate` from a fresh set of skill instances
/// in aggregation order. Aggregation order mirrors today's
/// `SYSTEM_PROMPT` section order — BBC → PlaybackControl → NowPlaying →
/// ShoppingList → Timer → StopEverything → Weather — so the assembled
/// prompt matches the pre-S2.5 baseline up to bullet-grouping. The
/// snapshot test `assembled_prompt_matches_pre_s25_baseline` enforces
/// this.
pub fn build_llm_aggregate() -> LlmAggregate {
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(BbcSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(NowPlayingSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(StopEverythingSkill::new()),
        Box::new(WeatherSkill::new()),
    ];
    LlmAggregate::from_skills(&skills)
}

#[cfg(test)]
mod assembly_snapshot_tests;
#[cfg(test)]
mod router_tests;

/// Handles a skill needs at dispatch time. Carries the orchestrator's
/// `Arc<ServerState>` so skills can reach resolver, timer state,
/// now-playing state, and the activations hook through one parameter.
///
/// The handles surfaced here grow as skills migrate. Keep it narrow —
/// if a skill needs something that doesn't fit, that's a signal to revisit
/// the seam, not to widen the context indiscriminately.
pub struct OrchestratorContext {
    pub state: Arc<ServerState>,
}

impl OrchestratorContext {
    pub fn new(state: Arc<ServerState>) -> Self {
        Self { state }
    }
}

impl SkillContext for OrchestratorContext {}

pub type BoxedSkill = Box<dyn Skill<OrchestratorContext>>;

/// Walks a registered list of skills; first regex match wins. Falls through
/// to a designated skill (typically `BbcSkill`) when no skill's `try_match`
/// returns `Some`. Registration order is the policy — there is no
/// confidence-ranking step.
pub struct SkillRouter {
    skills: Vec<BoxedSkill>,
    fallthrough: BoxedSkill,
}

impl SkillRouter {
    pub fn new(skills: Vec<BoxedSkill>, fallthrough: BoxedSkill) -> Self {
        Self {
            skills,
            fallthrough,
        }
    }

    /// Walk the registry; first skill whose `try_dispatch` returns `Some`
    /// wins. If every skill returns `None`, the fallthrough skill's
    /// `try_dispatch` is called — it's contracted to always produce a
    /// result (typically by driving the LLM). Returns the dispatching
    /// skill's id alongside the outcome so failures still attribute
    /// correctly.
    pub async fn route(
        &self,
        ctx: &OrchestratorContext,
        utt: Utterance,
    ) -> (&'static str, Result<SkillOutcome, SkillFailure>) {
        for skill in &self.skills {
            if let Some(result) = skill.try_dispatch(ctx, &utt).await {
                let id = attributed_id(&result, skill.id());
                return (id, result);
            }
        }
        let result = self
            .fallthrough
            .try_dispatch(ctx, &utt)
            .await
            .expect("fallthrough skill must always produce a result");
        let id = attributed_id(&result, self.fallthrough.id());
        (id, result)
    }

    /// Read-only access for diagnostics / tests.
    pub fn skill_ids(&self) -> Vec<&'static str> {
        self.skills.iter().map(|s| s.id()).collect()
    }

    pub fn fallthrough_id(&self) -> &'static str {
        self.fallthrough.id()
    }
}

/// Prefer an `attributed_skill` override from the outcome (the functional
/// skill — e.g. `"weather"`, `"timer"`, `"bbc"`) over the dispatching
/// skill's own id. Failures fall back to the dispatching skill's id since
/// there's no outcome carrying an attribution.
fn attributed_id(
    result: &Result<SkillOutcome, SkillFailure>,
    fallback: &'static str,
) -> &'static str {
    match result {
        Ok(outcome) => outcome.attributed_skill.unwrap_or(fallback),
        Err(_) => fallback,
    }
}
