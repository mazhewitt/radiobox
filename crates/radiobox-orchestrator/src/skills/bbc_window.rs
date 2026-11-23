//! The episode-offer follow-up window and the turn that answers it.
//!
//! Split out of [`super::bbc`] (shrink-on-touch): the window builder is shared
//! by the bare stepping path, the topic path and the spoken list, and the
//! answer turn is the single place a windowed pick becomes a play.

use radiobox_voice::skill::{Clarification, ClarificationKind, FollowUp, IntentVia};
use radiobox_voice::skill::{SkillFailure, SkillOutcome};
use serde_json::json;

use super::OrchestratorContext;
use crate::resolve;

/// How long the unheard-episode window stays open. Shorter than the "did you
/// mean" window: the prompt names no titles, and the answer is yes or no.
const BBC_EPISODE_OFFER_WINDOW_MS: u64 = 12_000;

/// The unheard-episode offer (`episode-navigation`): a `PickFrom` window with
/// exactly one candidate — the newest unheard episode of the latest episode's
/// edition — and a dismissal fallback that plays the latest anyway.
///
/// Why `PickFrom` with one candidate rather than a new yes/no kind: the answer
/// space genuinely IS one candidate ("find one you haven't listened to" has
/// exactly one referent), and the shipped confirm-the-guess window is the same
/// shape. What is new is not the kind but the DISMISSAL outcome, which is why
/// the change landed as `on_dismiss` (design decision 6).
///
/// The candidate `id` is a machine handle
/// (`episode-<programme_id>-<episode_pid>`) because the spoken label cannot
/// name an episode pid; the `label` is the confirmation body the re-entry turn
/// speaks, which is why it carries the programme as well as the episode title.
pub(super) fn bbc_episode_offer_outcome(
    via: IntentVia,
    ask: &crate::on_demand::EpisodeAsk,
) -> SkillOutcome {
    let candidate = radiobox_voice::skill::Candidate {
        id: ask.candidate_id(),
        label: ask.candidate_label(),
    };
    let latest = radiobox_voice::skill::Candidate {
        id: ask.latest_id(),
        label: ask.latest_label(),
    };
    // The two questions differ in exactly two places: the wording, and whether
    // a dismissal has anywhere to go. "Shall I play the one before?" is a
    // question the user can decline outright, so a "no" plays NOTHING (D3);
    // only the unheard offer falls back to the latest.
    let (prompt_spoken, on_dismiss) = match &ask.kind {
        crate::on_demand::EpisodeAskKind::UnheardOffer => (
            crate::skills::episode_play::UNHEARD_OFFER_PROMPT.to_string(),
            // "No" plays the latest anyway (spec: "No plays the latest anyway").
            Some(radiobox_voice::skill::DismissFallback::RunCandidate { candidate: latest }),
        ),
        crate::on_demand::EpisodeAskKind::BeforeNewest => (
            crate::skills::episode_play::before_newest_prompt(&ask.candidate.title),
            None,
        ),
        // An ambiguous topic match: several episodes, named in the order the
        // scorer returned them. A "no" plays NOTHING — there is no "the one
        // they probably meant" to fall back to, which is the whole reason the
        // question was asked.
        // The spoken list: the same window, its own wording. A "no" plays
        // nothing here either — the list was an offer, not a guess.
        crate::on_demand::EpisodeAskKind::ListOffer { candidates } => (
            crate::skills::episode_play::list_prompt(
                &candidates
                    .iter()
                    .map(|e| e.title.as_str())
                    .collect::<Vec<_>>(),
            ),
            None,
        ),
        crate::on_demand::EpisodeAskKind::Choose { candidates } => (
            crate::skills::episode_play::choose_prompt(
                &candidates
                    .iter()
                    .map(|e| e.title.as_str())
                    .collect::<Vec<_>>(),
            ),
            None,
        ),
    };
    // One candidate for the two yes/no offers; the whole list for `Choose`.
    // The ids keep the one-candidate scheme (`episode-<programme>-<pid>`) so
    // the `RunAnswer` re-entry parses them exactly as it already does, and the
    // labels carry the programme because the re-entry turn speaks the label.
    let candidates = match &ask.kind {
        crate::on_demand::EpisodeAskKind::Choose { candidates }
        | crate::on_demand::EpisodeAskKind::ListOffer { candidates } => candidates
            .iter()
            .map(|e| radiobox_voice::skill::Candidate {
                id: crate::skills::episode_play::encode_episode_candidate_id(
                    &ask.programme_id,
                    &e.episode_pid,
                ),
                label: format!("{}, {}", ask.query, e.title),
            })
            .collect(),
        _ => vec![candidate.clone()],
    };
    let topic_ask = matches!(ask.kind, crate::on_demand::EpisodeAskKind::Choose { .. });
    let clarification = Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::PickFrom,
        candidates: candidates.clone(),
        original_query: ask.query.clone(),
        prompt_spoken,
        rounds_used: 0,
        on_dismiss,
    };
    SkillOutcome {
        reply_text: None,
        via,
        tool: None,
        result: json!({
            "clarify": true,
            "kind": "pick_from",
            "programme": ask.query,
            "episode_offer": true,
            "topic_ask": topic_ask,
            "candidates": candidates
                .iter()
                .map(|c| json!({ "id": c.id, "label": c.label }))
                .collect::<Vec<_>>(),
        }),
        confirmation: None,
        activation_args: json!({ "name": ask.query }),
        attributed_skill: Some("bbc"),
        follow_up: Some(FollowUp {
            window_ms: BBC_EPISODE_OFFER_WINDOW_MS,
            clarification,
        }),
    }
}

/// Play a specific episode, chosen by a reply to the unheard-episode window.
///
/// Reached on BOTH answers: "yes" (the offered unheard episode) and "no" (the
/// dismissal fallback's latest episode) re-enter through the same
/// `FollowUpAction::RunAnswer` path, differing only in which candidate rides
/// along. `spoken_label` is the candidate's label — the confirmation body —
/// and the resume suffix is added here from the listing's memory flags.
pub(super) async fn dispatch_episode_answer(
    ctx: &OrchestratorContext,
    programme_id: &str,
    episode_pid: &str,
    spoken_label: &str,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let cfg = ctx.state.config.as_ref();

    // Best-effort: the listing supplies this episode's own resume point. A
    // failure costs the seek and the suffix, never the play.
    let resume_from_s = match resolve::programme_episodes(cfg, programme_id, None).await {
        Ok(listing) => listing
            .episodes
            .iter()
            .find(|e| e.episode_pid == episode_pid)
            .and_then(|e| e.resume_from_s)
            .filter(|s| *s >= 120.0)
            .map(|s| s as u32),
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id,
                "episode listing unavailable on the answer turn"
            );
            None
        }
    };

    super::bbc_step::play_known_episode(
        ctx,
        programme_id,
        spoken_label,
        Some(episode_pid),
        None,
        false,
        resume_from_s,
        None,
        via,
    )
    .await
}

#[cfg(test)]
#[path = "bbc_window_dismissal_tests.rs"]
mod bbc_window_dismissal_tests;
