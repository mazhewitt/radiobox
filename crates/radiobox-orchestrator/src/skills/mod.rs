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

use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::skill::{Claim, Skill, SkillContext, SkillFailure, SkillOutcome, Utterance};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use serde::Serialize;
use tracing::{info, warn};
use uuid::Uuid;

use crate::server::ServerState;

pub mod bbc;
pub mod bbc_list;
pub mod bbc_step;
pub mod bbc_window;
pub mod classifier;
pub mod control_lights;
pub mod courtesy;
pub mod duration;
pub mod episode_play;
pub mod episode_step;
pub mod episode_topic;
pub mod help;
pub mod llm_fallthrough;
pub mod maths;
pub mod mr_green_loader;
pub mod now_playing;
mod picker;
pub mod playback_control;
pub mod reclaim_speaker;
pub mod registry;
mod scoped_extract;
pub mod shared;
pub mod shopping_item_check;
pub mod shopping_item_gate;
pub mod shopping_list;
pub mod spotify;
pub mod stop_everything;
pub mod timer;
pub mod waste_collection;
pub mod weather;
pub mod zone;
pub use bbc::BbcSkill;
pub use control_lights::ControlLightsSkill;
pub use courtesy::CourtesySkill;
pub use help::{HelpCatalog, HelpSkill};
pub use llm_fallthrough::LlmAggregate;
pub use llm_fallthrough::LlmFallthroughSkill;
pub use maths::MathsSkill;
pub use now_playing::NowPlayingSkill;
pub use picker::{PickerConfig, PickerKind, PickerMechanism};
pub use playback_control::PlaybackControlSkill;
pub use reclaim_speaker::ReclaimSpeakerSkill;
pub use registry::{SkillRegistry, SkillRegistryBuilder};
pub use shopping_list::ShoppingListSkill;
pub use spotify::SpotifySkill;
pub use stop_everything::StopEverythingSkill;
pub use timer::TimerSkill;
pub use waste_collection::WasteCollectionSkill;
pub use weather::WeatherSkill;
pub use zone::ZoneSwitchSkill;

use picker::{Picker, PickerOutcome};

/// Score threshold (D4) above which a resolver catalog-match probe hit is
/// confident enough to dispatch BBC directly, skipping the picker. Below
/// this, the match is discarded and the turn falls through to phase 2
/// exactly as if the probe had missed.
const INDEX_PROBE_CONFIDENCE_THRESHOLD: f32 = 0.9;

/// Which path produced the turn's outcome. Mirrors the spec's
/// `route_path` diagnostic on the activations row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutePath {
    /// A skill's `claim` returned `Some` — no picker LLM, no aggregator.
    Claimed,
    /// No skill claimed, but a confident (score >= 0.9) resolver
    /// catalog-match probe hit — BBC dispatched directly on the matched
    /// entry's title, no picker LLM. See `provider-routing-index-probe` §3.
    IndexProbed,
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
            RoutePath::IndexProbed => "index_probed",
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
#[cfg(test)]
mod skill_routing_provider_clue_claims_tests;
#[cfg(test)]
mod skill_routing_bare_next_playback_control_refusal_tests;
#[cfg(test)]
mod skill_routing_skip_phrasings_tests;
#[cfg(test)]
mod skill_routing_bare_stop_not_timer_tool_tests;
#[cfg(test)]
mod spotify_bare_play_tests;
#[cfg(test)]
mod skill_routing_manifest_derived_views_tests;
#[cfg(test)]
mod skill_routing_manifest_drives_dispatch_picker_and_aggregator_tests;
#[cfg(test)]
mod spotify_degraded_stop_trigger_independence_tests;
#[cfg(test)]
mod spotify_drift_tests;
#[cfg(test)]
mod stop_everything_spotify_tests;
#[cfg(test)]
mod spotify_playback_aggregator_latest_episode_tests;
#[cfg(test)]
mod spotify_playback_bare_play_and_episode_selector_tests;
#[cfg(test)]
mod spotify_search_fallback_tests;
#[cfg(test)]
mod provider_named_resume_spotify_play_records_last_spotify_tests;
#[cfg(test)]
mod speech_understanding_aggregator_per_skill_assembly_tests;

/// Where to fan out the result of an inbound text command back to the
/// originating channel. Today only WhatsApp inbound (`POST /whatsapp/inbound`)
/// sets this; ASR `/listen` and HTTP `/say` leave it as `None` so all
/// existing callers compile unchanged.
#[derive(Debug, Clone)]
pub struct WaReplyTarget {
    pub chat_jid: String,
    pub message_id: String,
}

/// Originating channel for a turn. Skills consult this to decide whether
/// they can speak via the satellite (canned WAVs, Piper TTS) or must
/// respond text-only. Set once at context construction; never mutated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Wakeword → ASR → /listen. Speaks via satellite canned WAVs + Piper.
    Voice,
    /// HTTP /say (test harness, scripted utterances). Renders prose to the
    /// response body; satellite is silent.
    Say,
    /// WhatsApp inbound. Fans out reactions + reply to `wa_reply_to`;
    /// satellite is silent.
    Whatsapp,
}

impl Channel {
    /// Whether a turn on this channel can actually ASK the user something and
    /// receive an answer — i.e. whether `SkillOutcome::follow_up` is honoured.
    ///
    /// Only `/listen` arms a window: it holds the microphone, speaks
    /// `prompt_spoken`, sets a deadline, and routes the reply back through
    /// `http/listen/follow_up.rs`. `/say` and the WhatsApp inbound fan-out both
    /// build a `SkillOutcome` and **drop `follow_up` on the floor** — neither
    /// file so much as mentions the field.
    ///
    /// That silent drop is why this predicate exists rather than skills simply
    /// returning a window and hoping. On WhatsApp it was worse than a no-op:
    /// `dispatch_and_fanout` treats any `Ok(outcome)` as success and reacts ▶️,
    /// so an unhonoured question became a "played" checkmark followed by
    /// silence — an affirmative success signal for a turn where nothing played
    /// and nothing was asked. Strictly worse than the blind play this change
    /// removes, because at least a blind play told the user something happened.
    ///
    /// A skill that would ask on a channel returning `false` here MUST degrade
    /// to a refusal, so the user gets an observable not-success (❌ + spoken
    /// error on WhatsApp, an error envelope on `/say`) instead. Wiring a real
    /// window into those channels is a design job — they have no window
    /// primitive at all — and is deliberately not attempted here.
    pub fn can_open_follow_up_window(self) -> bool {
        match self {
            Channel::Voice => true,
            Channel::Say | Channel::Whatsapp => false,
        }
    }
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
    /// Originating channel for this turn. Defaults to `Channel::Voice` so
    /// the bulk of test setups and the `/listen` path stay terse.
    pub channel: Channel,
    /// When set, the dispatching layer fans out the turn result back to
    /// WhatsApp (reaction + optional prose reply). `None` for voice and
    /// `/say` callers. See `whatsapp_inbound.rs`.
    pub wa_reply_to: Option<WaReplyTarget>,
    /// True when this dispatch is resolving a no-wake follow-up REPLY (the
    /// `source=follow_up` executor sets it for its picker/skill re-dispatch).
    /// A skill consults it to NOT offer a second follow-up window on a turn
    /// that itself arrived via the window — a second recoverable failure
    /// returns the terminal error instead of re-prompting (one-hop). Default
    /// `false` for the ordinary wake path.
    pub is_follow_up: bool,
    /// The `id` of the candidate a class-3 follow-up answer selected, when
    /// this dispatch is that answer's re-entry. The executor re-enters a
    /// skill with the candidate's spoken LABEL as the utterance, which is
    /// all a title-shaped candidate needs; a candidate that stands for
    /// something the skill cannot re-derive from words (the BBC skill's
    /// `episode-<programme>-<pid>`) reads its machine handle from here.
    /// `None` on every wake turn and for skills that don't mint such ids.
    pub follow_up_candidate_id: Option<String>,
    /// True only when this dispatch is the reply to the shopping item check's
    /// "What should I add?" (a `ShoppingItem` window): the item's second
    /// attempt, checked again but never asked about. Not implied by
    /// `is_follow_up` — a continuation-joined add is still a first attempt.
    pub shopping_item_reply: bool,
}

impl OrchestratorContext {
    pub fn new(state: Arc<ServerState>) -> Self {
        Self {
            state,
            channel: Channel::Voice,
            wa_reply_to: None,
            is_follow_up: false,
            follow_up_candidate_id: None,
            shopping_item_reply: false,
        }
    }

    pub fn with_channel(state: Arc<ServerState>, channel: Channel) -> Self {
        Self {
            state,
            channel,
            wa_reply_to: None,
            is_follow_up: false,
            follow_up_candidate_id: None,
            shopping_item_reply: false,
        }
    }

    pub fn with_wa_reply_to(state: Arc<ServerState>, target: WaReplyTarget) -> Self {
        Self {
            state,
            channel: Channel::Whatsapp,
            wa_reply_to: Some(target),
            is_follow_up: false,
            follow_up_candidate_id: None,
            shopping_item_reply: false,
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

    /// Build a router from a fully-validated `SkillRegistry`. Consumes
    /// the registry's dispatch list and pairs it with the
    /// caller-constructed fallthrough (typically `LlmFallthroughSkill`
    /// built from `LlmAggregate::from_registry(&registry)`).
    pub fn from_registry(registry: SkillRegistry, fallthrough: BoxedSkill) -> Self {
        Self::new(registry.into_dispatch_list(), fallthrough)
    }

    /// Attach a picker constructed from the given advertised-skill set and
    /// configuration. The advertised set is the subset of skills with a
    /// scoped dispatch path; the picker emits one of these ids (or the
    /// aggregator id) per turn.
    pub fn with_picker(mut self, advertised: &[BoxedSkill], cfg: PickerConfig) -> Self {
        self.picker = Some(Picker::new(advertised, cfg));
        self
    }

    /// Attach a picker whose advertised id set is taken from the
    /// registry's manifests. Picks up dispatch-list skills with
    /// `manifest.picker_advertised: true`; the picker reads each skill's
    /// `id()` and `description()`.
    pub fn with_picker_from_registry(mut self, cfg: PickerConfig) -> Self {
        let advertised: Vec<&dyn Skill<OrchestratorContext>> = self
            .skills
            .iter()
            .filter(|s| s.manifest().picker_advertised)
            .map(|s| s.as_ref())
            .collect();
        self.picker = Some(Picker::from_refs(&advertised, cfg));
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
        if let Some(claimed) = self.route_claimed_at(ctx, &utt, started_at).await {
            return claimed;
        }
        self.route_unclaimed_at(ctx, utt, started_at).await
    }

    /// Phase 1 only — the deterministic pre-claims (regex `claim`s). `Some`
    /// when a skill claimed and dispatched; `None` when nothing claimed, and
    /// the caller may then finish with [`Self::route_unclaimed`]. Splitting
    /// `route` this way lets `/listen` check a truncated transcript against
    /// the pre-claims BEFORE deciding to open a continuation window
    /// (`.scratch/satellite-post-wake-endpointing/02`).
    pub async fn route_claimed(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<RouteResult> {
        self.route_claimed_at(ctx, utt, Instant::now()).await
    }

    /// Phases 1.5–3 (index probe, picker, aggregator) for an utterance no
    /// skill claimed. `route_claimed` + `route_unclaimed` ≡ `route`.
    pub async fn route_unclaimed(&self, ctx: &OrchestratorContext, utt: Utterance) -> RouteResult {
        self.route_unclaimed_at(ctx, utt, Instant::now()).await
    }

    async fn route_claimed_at(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        started_at: Instant,
    ) -> Option<RouteResult> {
        // Phase 1: claim. First Some wins; no LLM call.
        for skill in &self.skills {
            if let Some(claim) = skill.claim(ctx, utt).await {
                let result = skill.dispatch(ctx, utt, claim).await;
                let skill_id = attributed_id(&result, skill.id());
                let route_path = RoutePath::Claimed;
                self.log_route(route_path, None, None, started_at, skill_id);
                return Some(RouteResult {
                    skill_id,
                    result,
                    route_path,
                    picker_pick: None,
                    picker_invalid_response: false,
                    picker_kind: None,
                });
            }
        }
        None
    }

    async fn route_unclaimed_at(
        &self,
        ctx: &OrchestratorContext,
        utt: Utterance,
        started_at: Instant,
    ) -> RouteResult {
        // Phase 1.5: index probe (provider-routing-index-probe §3.2). Only
        // for utterances shaped like a play command — anything else skips
        // the probe entirely, no network call. A confident hit (score >=
        // threshold) dispatches BBC directly, no picker LLM. Anything else
        // — no match, or a match below threshold — falls through to phase
        // 2 byte-identically to today; D6 gates any Spotify-elimination
        // default on a separate issue, so this must not alter any
        // non-confident turn.
        //
        // A bare stepping phrase ("play the next episode") is a cursor command,
        // never a title: it skips the probe in every playback state, so it can
        // never hit the real programme "The Next Episode" (search-improvements/11
        // unit 2, decision 2026-11-14). Same predicate BbcSkill's stepping
        // claim uses — one pattern list, not a copy. It tests the extracted
        // SUBJECT, not the utterance: STEP_PATTERNS only allow a `play` /
        // `put on` prefix, while the probe also takes `listen to` / `stick on`.
        if let Some(subject) = bbc::extract_play_subject(&utt.text)
            .filter(|s| bbc_step::step_selector_token(s).is_none())
        {
            // Span so the up-to-300ms probe latency shows up in the
            // /listen waterfall like every other leg (latency-observability),
            // instead of being an invisible cost on turns that miss and
            // fall through to the picker anyway.
            let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
            let probe_span = SpanGuard::start("orchestrator", "orch.catalog_probe", turn_id);
            let probe_result = crate::resolve::catalog_match(&ctx.state.config, &subject).await;
            // Three outcomes, not two. A match BELOW the threshold is not the
            // same event as no match at all: it is the one that carries the
            // score the 0.9 threshold would be retuned from, so it gets its
            // own label and keeps its score. `miss_or_error` stays coarse
            // because `catalog_match` collapses every failure (timeout,
            // 4xx/5xx, unparseable body, connection refused) to `None` by
            // contract — indistinguishable here from a confident "no match".
            // `source` names the corpus a match came from (directory or
            // programmes index); absent only from an older resolver.
            let with_source = |span: SpanGuard, m: &crate::resolve::CatalogMatch| match m.source {
                Some(src) => span.attr("source", src.as_str()),
                None => span,
            };
            match &probe_result {
                Some(m) if m.score >= INDEX_PROBE_CONFIDENCE_THRESHOLD => {
                    with_source(probe_span.attr("outcome", "routed"), m)
                        .attr("score", m.score as f64)
                        .end(true)
                }
                Some(m) => with_source(probe_span.attr("outcome", "below_threshold"), m)
                    .attr("score", m.score as f64)
                    .end(true),
                None => probe_span.attr("outcome", "miss_or_error").end(true),
            }
            if let Some(m) = probe_result {
                if m.score >= INDEX_PROBE_CONFIDENCE_THRESHOLD {
                    match self.skill_by_id("bbc") {
                        Some(skill) => {
                            // IMPORTANT: the payload is the catalog's own
                            // `title`, NOT `m.pid`. `ResolvedPlayable::Audio`
                            // is documented (and every other caller treats
                            // it) as the on-demand name as heard/spoken —
                            // `play_confirmation_text` formats it verbatim
                            // into the spoken "Playing {name}" confirmation,
                            // so a PID here would be read aloud to the user.
                            // The title re-resolves to the SAME entry: the
                            // resolver's audio_search path scores it via the
                            // identical `bestTokenMatch`/`scoreTitle` +
                            // freshness tie-break that `catalogMatch` already
                            // ran, at score 1.0 (exact title). Do not
                            // "optimise" this back to the PID.
                            let resolved = ResolvedCommand {
                                playable: ResolvedPlayable::Audio {
                                    name: m.title,
                                    episode: None,
                                },
                                heard_text: utt.text.trim().to_string(),
                            };
                            let claim = Claim::empty().with_resolved(resolved);
                            let result = skill.dispatch(ctx, &utt, claim).await;
                            let skill_id = attributed_id(&result, skill.id());
                            let route_path = RoutePath::IndexProbed;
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
                        None => {
                            // Should be unreachable in production (the
                            // "bbc" skill is always registered) — but a
                            // rename/removal must be visible, not a silent
                            // permanent degrade to "probe never routes".
                            warn!(
                                "[router] index probe hit a confident catalog match (score={:.2}) \
                                 but no \"bbc\" skill is registered; falling through to phase 2",
                                m.score
                            );
                        }
                    }
                }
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

    /// Picker-confident-or-discard routing for the no-wake follow-up
    /// command arm (the open-mic guardrail). Runs the claim + picker phases
    /// ONLY — NEVER the aggregator fallthrough a wake-initiated turn gets.
    ///
    /// Returns `Some(result)` when a skill claimed (regex) or the picker
    /// confidently routed to a real (non-aggregator) skill; `None` when the
    /// picker was unsure (`InvalidResponse`), named an unknown id, chose the
    /// aggregator, or there is no picker configured.
    ///
    /// EXECUTOR CONTRACT (so the command arm is unambiguous): the caller does
    /// NOT need to distinguish a regex claim from a picker route. Compute
    ///   `decide_command_arm(&pending, &reply, routed.map(|rr| (rr.skill_id, RoutedDispatch::of(&rr.result))))`
    /// — i.e. `None` → discard; `Some(Ok)` → run; `Some(Err)` → the open-
    /// prompt answer re-entry (no tool, on the asking skill) or a voiced
    /// failure (`follow_up::decide_command_arm`). A regex claim IS treated as a
    /// confident route (anchored + deterministic, at least as reliable as a
    /// picker LLM pick), and the `result.is_ok()` (tool-produced ⇒ all
    /// required args resolved) check is the resolution guard that enforces
    /// the "confident COMPLETE command" bar. A no-wake capture thus still
    /// clears a higher bar than a wake turn (which would fall through to the
    /// aggregator); here there is no aggregator net.
    pub async fn route_picker_only(
        &self,
        ctx: &OrchestratorContext,
        utt: Utterance,
    ) -> Option<RouteResult> {
        let started_at = Instant::now();

        // Phase 1: claim (regex). First Some wins; no LLM, no aggregator.
        for skill in &self.skills {
            if let Some(claim) = skill.claim(ctx, &utt).await {
                let result = skill.dispatch(ctx, &utt, claim).await;
                let skill_id = attributed_id(&result, skill.id());
                let route_path = RoutePath::Claimed;
                self.log_route(route_path, None, None, started_at, skill_id);
                return Some(RouteResult {
                    skill_id,
                    result,
                    route_path,
                    picker_pick: None,
                    picker_invalid_response: false,
                    picker_kind: None,
                });
            }
        }

        // Phase 2: picker. Without a picker there is no confident route to
        // be had on the no-aggregator path → discard.
        let picker = self.picker.as_ref()?;
        match picker.pick(&utt).await {
            PickerOutcome::Picked { id, mechanism } if id != self.fallthrough.id() => {
                let skill = self.skill_by_id(&id)?;
                let claim = radiobox_voice::skill::Claim::empty();
                let result = skill.dispatch(ctx, &utt, claim).await;
                let skill_id = attributed_id(&result, skill.id());
                let route_path = RoutePath::PickerRouted;
                self.log_route(route_path, Some(&id), Some(mechanism), started_at, skill_id);
                Some(RouteResult {
                    skill_id,
                    result,
                    route_path,
                    picker_pick: Some(id),
                    picker_invalid_response: false,
                    picker_kind: Some(mechanism),
                })
            }
            // Picker chose the aggregator id, or emitted an invalid token:
            // NO aggregator net on the no-wake path — discard.
            _ => None,
        }
    }

    /// Dispatch an utterance directly to a NAMED skill, bypassing claim +
    /// picker. Used by the no-wake follow-up executor to re-enter the
    /// originating skill (`pending.skill`) on an in-context `answer{id}`
    /// (class 3) — the candidate has already been chosen, so the skill just
    /// runs its scoped dispatch on the candidate utterance. Returns `None`
    /// if no skill with `skill_id` is registered (the caller discards).
    pub async fn dispatch_to_skill(
        &self,
        ctx: &OrchestratorContext,
        skill_id: &str,
        utt: Utterance,
    ) -> Option<RouteResult> {
        let claim = radiobox_voice::skill::Claim::empty();
        self.dispatch_claimed(ctx, skill_id, utt, claim).await
    }

    /// Phase 1 only, WITHOUT dispatching: the first skill whose deterministic
    /// `claim` takes `utt` (no picker, no classifier, no LLM), with its claim
    /// for [`Self::dispatch_claimed`]. The shopping item question uses it to
    /// tell a real command spoken into its window from the item.
    pub async fn claim_only(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<(&'static str, radiobox_voice::skill::Claim)> {
        for skill in &self.skills {
            if let Some(claim) = skill.claim(ctx, utt).await {
                return Some((skill.id(), claim));
            }
        }
        None
    }

    /// [`Self::dispatch_to_skill`] with the skill's own claim.
    pub async fn dispatch_claimed(
        &self,
        ctx: &OrchestratorContext,
        skill_id: &str,
        utt: Utterance,
        claim: radiobox_voice::skill::Claim,
    ) -> Option<RouteResult> {
        let started_at = Instant::now();
        let skill = self.skill_by_id(skill_id)?;
        let result = skill.dispatch(ctx, &utt, claim).await;
        let resolved_id = attributed_id(&result, skill.id());
        // The skill was pre-chosen (the follow-up `answer{id}` already named
        // it) — no picker ran. Record as `Claimed` with NO `picker_pick`, so
        // class-3 follow-up turns don't inflate picker analytics. (Group 7.2
        // may add a dedicated `FollowUpDirect` route_path.)
        let route_path = RoutePath::Claimed;
        self.log_route(route_path, None, None, started_at, resolved_id);
        Some(RouteResult {
            skill_id: resolved_id,
            result,
            route_path,
            picker_pick: None,
            picker_invalid_response: false,
            picker_kind: None,
        })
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
