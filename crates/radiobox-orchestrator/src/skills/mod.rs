//! Skills router and the orchestrator-side `SkillContext`.
//!
//! The router walks a `Vec<Box<dyn Skill<OrchestratorContext>>>` in
//! registration order. First match wins. If no skill's `try_match` returns
//! `Some`, the router falls through to a designated fallthrough skill,
//! invoking its `dispatch` with [`radiobox_voice::SkillMatch::fallthrough`]
//! so the skill can drive its default path (typically: run the LLM).
//!
//! Per-skill modules are added by tasks 3 and 4 of openspec change
//! `skills-router`. This file holds only the trait-object plumbing and the
//! concrete `OrchestratorContext` that skills receive at dispatch time.

use std::sync::Arc;

use radiobox_voice::skill::{
    Skill, SkillContext, SkillFailure, SkillMatch, SkillOutcome, Utterance,
};

use crate::server::ServerState;

pub mod bbc;
pub mod now_playing;
pub mod playback_control;
pub mod shopping_list;
pub mod shared;
pub mod stop_everything;
pub mod timer;
pub use bbc::BbcSkill;
pub use now_playing::NowPlayingSkill;
pub use playback_control::PlaybackControlSkill;
pub use shopping_list::ShoppingListSkill;
pub use stop_everything::StopEverythingSkill;
pub use timer::TimerSkill;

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

    /// Walk the registry; first skill whose `try_match` returns `Some` runs
    /// its `dispatch`. If no skill matches, the fallthrough skill's
    /// `dispatch` is called with `SkillMatch::fallthrough(utt)`. The result
    /// carries either a successful `SkillOutcome` or a `SkillFailure` the
    /// caller maps to an HTTP error response.
    ///
    /// Also returns the id of the skill that dispatched (for activation
    /// records) — separate from the outcome because failures still need
    /// to be attributed to the originating skill.
    pub async fn route(
        &self,
        ctx: &OrchestratorContext,
        utt: Utterance,
    ) -> (&'static str, Result<SkillOutcome, SkillFailure>) {
        for skill in &self.skills {
            if let Some(m) = skill.try_match(&utt) {
                return (skill.id(), skill.dispatch(ctx, m).await);
            }
        }
        let m = SkillMatch::fallthrough(utt);
        (self.fallthrough.id(), self.fallthrough.dispatch(ctx, m).await)
    }

    /// Read-only access for diagnostics / tests.
    pub fn skill_ids(&self) -> Vec<&'static str> {
        self.skills.iter().map(|s| s.id()).collect()
    }

    pub fn fallthrough_id(&self) -> &'static str {
        self.fallthrough.id()
    }
}
