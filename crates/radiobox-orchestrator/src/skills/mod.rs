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
use std::time::Instant;

use radiobox_voice::skill::{Skill, SkillContext, SkillFailure, SkillOutcome, Utterance};
use serde::Serialize;
use tracing::info;

use crate::server::ServerState;

pub mod bbc;
pub mod classifier;
pub mod llm_fallthrough;
pub mod maths;
pub mod now_playing;
mod picker;
pub mod playback_control;
pub mod shared;
pub mod shopping_list;
pub mod spotify;
pub mod stop_everything;
pub mod timer;
pub mod weather;
pub use bbc::BbcSkill;
pub use llm_fallthrough::LlmAggregate;
pub use llm_fallthrough::LlmFallthroughSkill;
pub use maths::MathsSkill;
pub use now_playing::NowPlayingSkill;
pub use picker::{PickerConfig, PickerKind, PickerMechanism};
pub use playback_control::PlaybackControlSkill;
pub use shopping_list::ShoppingListSkill;
pub use spotify::SpotifySkill;
pub use stop_everything::StopEverythingSkill;
pub use timer::TimerSkill;
pub use weather::WeatherSkill;

use picker::{Picker, PickerOutcome};

/// Build the default `LlmAggregate` from a fresh set of skill instances
/// in aggregation order. Aggregation order mirrors today's
/// `SYSTEM_PROMPT` section order — BBC → PlaybackControl → NowPlaying →
/// ShoppingList → Timer → StopEverything → Weather — so the assembled
/// prompt matches the pre-S2.5 baseline up to bullet-grouping. The
/// snapshot test `assembled_prompt_matches_pre_s25_baseline` enforces
/// this.
///
/// Weather is included in the aggregator at all times, even when the
/// skill-picker flag is on. The picker is an OVERLAY on the text-routable
/// fast path: it preempts the aggregator for picker-routable utterances
/// and routes weather to its scoped LLM call. Picker-invalid-response
/// utterances and the `gemma_text` test-fallback path (placeholder text
/// when ASR is unreachable) still need to reach a tool — so the aggregator
/// retains weather as a safety net. The spec's "scoped call uses only
/// its own tools" requirement applies to the scoped call, not to the
/// aggregator's union.
pub fn build_llm_aggregate() -> LlmAggregate {
    // Spotify is included in the aggregator as an ASR-degraded safety
    // net (see `feedback_add_play_spotify_to_aggregator`). Its
    // `system_prompt_fragment` + `tool_subset` are static and don't
    // touch the SpotifyClient, so the stub SpotifySkill here is only
    // used for prompt/tool assembly. Real dispatch goes through
    // `dispatch_play_spotify` (which reads `ctx.state.spotify_client`
    // directly).
    let dummy_provider =
        std::sync::Arc::new(tokio::sync::RwLock::new(crate::spotify::Provider::Bbc));
    let dummy_client = std::sync::Arc::new(crate::spotify::SpotifyClient::for_prompt_assembly());
    let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(BbcSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(NowPlayingSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(StopEverythingSkill::new()),
        Box::new(WeatherSkill::new()),
        Box::new(SpotifySkill::new(dummy_client, dummy_provider)),
        // Maths is included as an ASR-degraded safety net (per
        // feedback_picker_as_overlay_not_replacement). Its try_dispatch=None
        // so it never fires on the aggregator path; only its prompt fragment
        // and tool subset contribute to the aggregator union.
        Box::new(MathsSkill::new()),
    ];
    LlmAggregate::from_skills(&skills)
}

/// Which path produced the turn's outcome. Mirrors the spec's
/// `route_path` diagnostic on the activations row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutePath {
    /// A skill's `claim` returned `Some` — no picker LLM, no aggregator.
    Claimed,
    /// No skill claimed; the skill-picker LLM chose a non-aggregator skill
    /// and that skill's `dispatch` ran.
    PickerRouted,
    /// Either: (a) flag off, (b) picker chose the aggregator id, or
    /// (c) picker emitted an invalid response — the aggregator
    /// (`LlmFallthroughSkill`) handled the turn.
    AggregatorFallthrough,
}

impl RoutePath {
    pub fn as_str(self) -> &'static str {
        match self {
            RoutePath::Claimed => "claimed",
            RoutePath::PickerRouted => "picker_routed",
            RoutePath::AggregatorFallthrough => "aggregator_fallthrough",
        }
    }
}

/// What the router emits per turn. The HTTP layer consumes `result` and
/// `skill_id`; the activations writer consumes the diagnostic fields.
pub struct RouteResult {
    pub skill_id: &'static str,
    pub result: Result<SkillOutcome, SkillFailure>,
    pub route_path: RoutePath,
    /// Set only when `route_path == PickerRouted` — the id the picker
    /// returned.
    pub picker_pick: Option<String>,
    /// True when the picker emitted a token outside the offered id set
    /// and the router fell through to the aggregator.
    pub picker_invalid_response: bool,
    /// Which mechanism produced the picker pick. `None` for claim and
    /// aggregator-fallthrough paths.
    pub picker_kind: Option<PickerMechanism>,
}

#[cfg(test)]
mod assembly_snapshot_tests;
#[cfg(test)]
mod router_tests;

/// Where to fan out the result of an inbound text command back to the
/// originating channel. Today only WhatsApp inbound (`POST /whatsapp/inbound`)
/// sets this; ASR `/listen` and HTTP `/say` leave it as `None` so all
/// existing callers compile unchanged.
#[derive(Debug, Clone)]
pub struct WaReplyTarget {
    pub chat_jid: String,
    pub message_id: String,
}

/// Handles a skill needs at dispatch time. Carries the orchestrator's
/// `Arc<ServerState>` so skills can reach resolver, timer state,
/// now-playing state, and the activations hook through one parameter.
///
/// The handles surfaced here grow as skills migrate. Keep it narrow —
/// if a skill needs something that doesn't fit, that's a signal to revisit
/// the seam, not to widen the context indiscriminately.
#[derive(Clone)]
pub struct OrchestratorContext {
    pub state: Arc<ServerState>,
    /// When set, the dispatching layer fans out the turn result back to
    /// WhatsApp (reaction + optional prose reply). `None` for voice and
    /// `/say` callers. See `whatsapp_inbound.rs`.
    pub wa_reply_to: Option<WaReplyTarget>,
}

impl OrchestratorContext {
    pub fn new(state: Arc<ServerState>) -> Self {
        Self {
            state,
            wa_reply_to: None,
        }
    }

    pub fn with_wa_reply_to(state: Arc<ServerState>, target: WaReplyTarget) -> Self {
        Self {
            state,
            wa_reply_to: Some(target),
        }
    }
}

impl SkillContext for OrchestratorContext {}

pub type BoxedSkill = Box<dyn Skill<OrchestratorContext>>;

/// Walks a registered list of skills; the first whose `claim` returns
/// `Some` wins. With the skill-picker flag off, no-claim falls through
/// directly to the aggregator skill (`LlmFallthroughSkill`) — today's
/// behaviour. With the flag on, no-claim invokes the skill-picker LLM
/// first; an invalid picker response falls through to the aggregator.
/// Registration order is the policy — there is no confidence-ranking
/// step.
pub struct SkillRouter {
    skills: Vec<BoxedSkill>,
    fallthrough: BoxedSkill,
    /// Picker is constructed at boot iff `RADIOBOX_SKILL_PICKER=1`; when
    /// absent, the router never invokes the picker and falls through
    /// directly to the aggregator.
    picker: Option<Picker>,
}

impl SkillRouter {
    pub fn new(skills: Vec<BoxedSkill>, fallthrough: BoxedSkill) -> Self {
        Self {
            skills,
            fallthrough,
            picker: None,
        }
    }

    /// Attach a picker constructed from the given advertised-skill set and
    /// configuration. The advertised set is the subset of skills with a
    /// scoped dispatch path; the picker emits one of these ids (or the
    /// aggregator id) per turn.
    pub fn with_picker(mut self, advertised: &[BoxedSkill], cfg: PickerConfig) -> Self {
        self.picker = Some(Picker::new(advertised, cfg));
        self
    }

    /// Walk the registry; the first skill whose `claim` returns `Some`
    /// wins and the router immediately calls its `dispatch`. If every
    /// skill returns `None` on `claim`, the fallthrough skill's
    /// `try_dispatch` is called — it's contracted to always produce a
    /// result (typically by driving the LLM). The returned
    /// [`RouteResult`] carries the dispatching skill's id alongside the
    /// outcome so failures still attribute correctly, plus the
    /// `route_path` diagnostic per the `skill-routing` capability.
    ///
    /// Behaviour is byte-identical with today for unmigrated skills + a
    /// router built without a picker: the default `claim` impl runs
    /// `try_dispatch` and caches the result, and the default `dispatch`
    /// impl returns that cached result.
    pub async fn route(&self, ctx: &OrchestratorContext, utt: Utterance) -> RouteResult {
        let started_at = Instant::now();

        // Phase 1: claim. First Some wins; no LLM call.
        for skill in &self.skills {
            if let Some(claim) = skill.claim(ctx, &utt).await {
                let result = skill.dispatch(ctx, &utt, claim).await;
                let skill_id = attributed_id(&result, skill.id());
                let route_path = RoutePath::Claimed;
                self.log_route(route_path, None, None, started_at, skill_id);
                return RouteResult {
                    skill_id,
                    result,
                    route_path,
                    picker_pick: None,
                    picker_invalid_response: false,
                    picker_kind: None,
                };
            }
        }

        // Phase 2: picker. Only if the picker is configured.
        let (picker_pick, picker_invalid_response) = if let Some(picker) = &self.picker {
            match picker.pick(&utt).await {
                PickerOutcome::Picked { id, mechanism } if id != self.fallthrough.id() => {
                    if let Some(skill) = self.skill_by_id(&id) {
                        let claim = radiobox_voice::skill::Claim::empty();
                        let result = skill.dispatch(ctx, &utt, claim).await;
                        let skill_id = attributed_id(&result, skill.id());
                        let route_path = RoutePath::PickerRouted;
                        self.log_route(
                            route_path,
                            Some(&id),
                            Some(mechanism),
                            started_at,
                            skill_id,
                        );
                        return RouteResult {
                            skill_id,
                            result,
                            route_path,
                            picker_pick: Some(id),
                            picker_invalid_response: false,
                            picker_kind: Some(mechanism),
                        };
                    }
                    // Picker named a valid id but we couldn't find the
                    // skill — treat as invalid response.
                    (Some(id), true)
                }
                PickerOutcome::Picked { id, .. } => {
                    // Picker explicitly chose the aggregator id.
                    (Some(id), false)
                }
                PickerOutcome::InvalidResponse { .. } => (None, true),
            }
        } else {
            (None, false)
        };

        // Phase 3: aggregator fallthrough.
        let result = self
            .fallthrough
            .try_dispatch(ctx, &utt)
            .await
            .expect("fallthrough skill must always produce a result");
        let skill_id = attributed_id(&result, self.fallthrough.id());
        let route_path = RoutePath::AggregatorFallthrough;
        self.log_route(
            route_path,
            picker_pick.as_deref(),
            None,
            started_at,
            skill_id,
        );
        RouteResult {
            skill_id,
            result,
            route_path,
            picker_pick,
            picker_invalid_response,
            picker_kind: None,
        }
    }

    fn skill_by_id(&self, id: &str) -> Option<&BoxedSkill> {
        self.skills.iter().find(|s| s.id() == id)
    }

    /// Structured `[router]` log line, emitted only when the picker is
    /// configured. With no picker attached, today's tracing is unchanged.
    fn log_route(
        &self,
        route_path: RoutePath,
        picker_pick: Option<&str>,
        picker_kind: Option<PickerMechanism>,
        started_at: Instant,
        skill_id: &str,
    ) {
        if self.picker.is_none() {
            return;
        }
        let latency_ms = started_at.elapsed().as_millis() as u64;
        info!(
            route_path = route_path.as_str(),
            picker_pick = picker_pick.unwrap_or("-"),
            picker_kind = picker_kind.map(|m| m.as_str()).unwrap_or("-"),
            skill = skill_id,
            latency_ms,
            "[router] turn routed"
        );
    }

    /// Read-only access for diagnostics / tests.
    pub fn skill_ids(&self) -> Vec<&'static str> {
        self.skills.iter().map(|s| s.id()).collect()
    }

    pub fn fallthrough_id(&self) -> &'static str {
        self.fallthrough.id()
    }

    pub fn picker_enabled(&self) -> bool {
        self.picker.is_some()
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
