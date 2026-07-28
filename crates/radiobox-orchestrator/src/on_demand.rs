use std::sync::Arc;
use std::time::Duration;

use radiobox_voice::ranker::{rank_candidates, RankResult};
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};

use crate::http::{map_resolve_error, record_playback_envelope, AppError};
use crate::ranking::{
    select, Candidate, ConfirmTrigger, RankDecision, ResolutionVerdict, Thresholds,
    CONFIRM_TRIGGER_NONE,
};
use crate::resolve;
use crate::server::ServerState;

const SEARCHING_ANNOUNCE_AFTER: Duration = Duration::from_millis(1500);

/// Outcome of consulting the LLM ranker over a candidate subset.
#[derive(Debug, PartialEq)]
pub(crate) enum LlmOutcome {
    /// Play the candidate at this index within the subset sent to the ranker.
    Play(usize),
    /// Refuse the resolution as `unknown_entity`.
    Refuse,
}

/// Pure policy mapping the ranker's result and the plausibility flag to an outcome
/// and the `rank_path` log label. Network-free so the Ollama-unreachable fallback
/// (the part that must never blind-play) is unit-testable without a live model.
///
/// - LLM picked an index → play it (`llm_ranked`).
/// - LLM returned an explicit null → refuse (`llm_none`).
/// - LLM response was malformed / out of range → refuse (`llm_invalid`).
/// - Ollama unreachable AND nothing cleared `MIN_PLAUSIBLE` → refuse, never
///   blind-play a weakly-scored candidate (`fallback_low_confidence`).
/// - Ollama unreachable but ≥1 candidate cleared `MIN_PLAUSIBLE` → no opinion was
///   ever formed; `subset[0]` is the best guess (`fallback_no_opinion`, the rename
///   of `fallback_deterministic` — same condition, same membership of the
///   `log-aggregation` alert's failure set; only the remedy changed).
///
/// The third element of the return is that last arm's *no-opinion* fact, returned
/// rather than re-derived from the `rank_path` string at the call site, so the two
/// cannot drift apart. It is not the same thing as the label: `rank_path` and
/// [`ConfirmTrigger`] are orthogonal dimensions that merely coincide on this one arm.
///
/// The candidate list is deliberately still not an input here — the `phonetic`
/// trigger is evaluated in [`verdict_for_outcome`], which is the function that knows
/// which candidate was chosen.
pub(crate) fn classify_llm_outcome(
    ranked: anyhow::Result<RankResult>,
    below_min_plausible: bool,
) -> (LlmOutcome, &'static str, bool) {
    match ranked {
        Ok(RankResult::Picked { index, .. }) => (LlmOutcome::Play(index), "llm_ranked", false),
        Ok(RankResult::NoMatch) => (LlmOutcome::Refuse, "llm_none", false),
        Ok(RankResult::Invalid) => (LlmOutcome::Refuse, "llm_invalid", false),
        Err(_) if below_min_plausible => (LlmOutcome::Refuse, "fallback_low_confidence", false),
        Err(_) => (LlmOutcome::Play(0), "fallback_no_opinion", true),
    }
}

/// Pure mapping from a settled ranker outcome to a [`ResolutionVerdict`] and the
/// confirmation trigger (if any), over the subset the ranker was actually shown (so
/// `Play(idx)` indexes `subset`, never the full candidate list).
///
/// The two no-opinion paths route to `Ambiguous`:
///
/// - `no_opinion` — the ranker never answered, so nothing formed a judgement;
/// - the chosen candidate carries `phonetic: true` — it was matched by sound, on
///   whichever path selected it, **including** an LLM pick (design D6).
///
/// When both apply the trigger is `NoOpinion`: it is the stronger statement,
/// describing a turn in which nothing formed a judgement at all.
///
/// As of group 4 an `Ambiguous` verdict no longer plays: `execute` turns it into a
/// [`PlayOutcome::Ask`] over [`offered_shortlist`], and the skill layer opens a
/// `PickFrom` window. The `confirm_trigger` attribute this function also returns
/// keeps measuring both trigger rates in Loki, unchanged.
///
/// Note what is NOT here: `RankDecision::DeterministicClear` never consults this
/// function and so never confirms. That is intentional and matches
/// `content-resolution`'s "The fast path never opens a window" scenario, and it is
/// not a hole in D6's promise — but the reason it is not a hole moved in group 4.
/// It used to be "the resolver keeps a phonetic-only match below
/// `HIGH_CONFIDENCE`", which rested on `RADIOBOX_RESOLVER_HIGH_CONFIDENCE` and
/// `RADIOBOX_RANK_HIGH_CONFIDENCE` — two independent env reads on two different
/// hosts, with no cross-check — agreeing. That was inert while the fast path could
/// not confirm and would have become a silent D6 bypass the moment it could, so
/// task 4.6 replaced it: `select` now refuses to deterministic-clear a
/// `phonetic: true` candidate outright, whatever its score and whatever either
/// threshold is set to, and the resolver additionally caps such a candidate's
/// emitted score (`PHONETIC_SCORE_CAP`).
pub(crate) fn verdict_for_outcome(
    outcome: &LlmOutcome,
    subset: &[&Candidate],
    no_opinion: bool,
) -> (ResolutionVerdict, Option<ConfirmTrigger>) {
    let LlmOutcome::Play(idx) = outcome else {
        return (ResolutionVerdict::Nothing, None);
    };
    let pick = subset[*idx].clone();

    let trigger = if no_opinion {
        Some(ConfirmTrigger::NoOpinion)
    } else if pick.phonetic {
        Some(ConfirmTrigger::Phonetic)
    } else {
        None
    };

    match trigger {
        None => (ResolutionVerdict::Confident(pick), None),
        Some(trigger) => {
            // The rest of the shortlist, in the resolver's score-descending order,
            // with the pick removed. Pick-free is the right shape for the TYPE
            // ("the rest"); the question actually put to the user re-inserts the
            // pick at the head — see [`offered_shortlist`], which is where the
            // order, dedupe, pick-inclusion and bound decisions live and are
            // pinned against a real construction (task 4.2).
            let alternatives: Vec<Candidate> = subset
                .iter()
                .enumerate()
                .filter(|(i, _)| i != idx)
                .map(|(_, c)| (*c).clone())
                .collect();
            (
                ResolutionVerdict::Ambiguous { pick, alternatives },
                Some(trigger),
            )
        }
    }
}

/// The most options a spoken `PickFrom` may offer.
///
/// This is a bound on a QUESTION ASKED ALOUD, not a display limit. The prompt is
/// read out in one breath and answered from memory, one round only (D3 — one
/// confirm per turn, so a long list cannot be paged), and every extra option adds
/// ~1.5 s of TTS to a window that closes on a deadline. Three options is about
/// where a spoken list stops being answerable: by the fourth, the first is gone.
pub(crate) const MAX_OFFERED: usize = 3;

/// The candidate set a clarification actually offers, built from the shortlist
/// already in hand — nothing new is fetched.
///
/// Three decisions are made here, and each is pinned by a test built from a real
/// `Ambiguous` construction rather than from a hand-written vector:
///
/// - **Order** is the resolver's score-descending order, inherited from `select`
///   (which sorts) via the subset the ranker was shown. Not re-sorted here.
/// - **The pick is offered, and offered first.** `ResolutionVerdict::Ambiguous`
///   keeps `alternatives` pick-free, which is the right shape for the type, but
///   the question put to the user must include the candidate the box was about to
///   play — omitting it would make the user's most likely intent the one answer
///   they cannot give. `content-resolution` says the same ("offering the
///   highest-scoring one first").
/// - **Deduped by id and by spoken label.** The resolver dedupes by
///   `programme_id`, which is not the same as being unambiguous aloud: the
///   directory carries two entries titled "More or Less" under different PIDs,
///   and "did you mean More or Less, or More or Less?" has no answerable form.
///   The id dedupe matters separately because the id is what the follow-up
///   decider validates an `answer:<id>` against. Known and accepted: the label
///   comparison is `trim().to_lowercase()` with no Unicode normalisation, so two
///   titles differing only in diacritics or quote style would both be offered.
///   Real BBC catalogue titles make that vanishingly unlikely, and normalising
///   here would fork a second title-normalisation rule away from the resolver's
///   canonical scorer, which is the thing `unify-candidate-scoring` exists to
///   prevent.
pub(crate) fn offered_shortlist(pick: &Candidate, alternatives: &[Candidate]) -> Vec<Candidate> {
    let mut offered: Vec<Candidate> = Vec::with_capacity(MAX_OFFERED);
    let mut seen_ids: Vec<String> = Vec::new();
    let mut seen_labels: Vec<String> = Vec::new();

    for c in std::iter::once(pick).chain(alternatives.iter()) {
        if offered.len() == MAX_OFFERED {
            break;
        }
        let label = c.title.trim().to_lowercase();
        if seen_ids.iter().any(|id| id == &c.programme_id) || seen_labels.contains(&label) {
            continue;
        }
        seen_ids.push(c.programme_id.clone());
        seen_labels.push(label);
        offered.push(c.clone());
    }
    offered
}

/// The question a turn asks instead of playing, carried from the resolution
/// decision up to the skill layer that owns the dialogue.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AskUser {
    /// The heard query, for `Clarification::original_query`.
    pub(crate) query: String,
    /// The options to offer, already ordered, deduped and bounded — see
    /// [`offered_shortlist`]. Never empty: an `Ambiguous` verdict always has a
    /// pick, and a closed `PickFrom` with no candidates is unanswerable.
    pub(crate) offered: Vec<Candidate>,
}

/// What a resolve-and-play attempt concluded. **Three outcomes, not two.**
///
/// The `Err` channel deliberately does NOT carry the question. `AppError` means
/// "this turn failed"; an ambiguous resolution is not a failure, it is a
/// question, and smuggling a success-shaped result through the error path would
/// make every call site's `?` silently wrong. So the third outcome is explicit
/// and every caller has to say what it does about it — which is the point, since
/// the answer differs by call site: `dispatch_audio` opens a follow-up window,
/// and a call site with no dialogue surface (the legacy `/mcp/tools/*` endpoints,
/// live radio) refuses via [`PlayOutcome::played_or_refuse`] rather than
/// blind-playing.
#[derive(Debug)]
pub(crate) enum PlayOutcome {
    /// Playback started; the value is the HTTP envelope payload.
    Played(Value),
    /// Nothing played. Ask the user first.
    Ask(AskUser),
}

impl PlayOutcome {
    /// The played envelope, or a refusal, for call sites that cannot ask.
    ///
    /// An unanswerable question is a refusal, never a blind play: that is the
    /// whole point of this change, and it must not be quietly undone by a call
    /// site that has no window to open.
    pub(crate) fn played_or_refuse(self, tool: &str, name: &str) -> Result<Value, AppError> {
        match self {
            PlayOutcome::Played(value) => Ok(value),
            PlayOutcome::Ask(_) => Err(AppError::UnknownEntity {
                tool: tool.to_string(),
                message: format!("No confident match for on-demand query: {name}"),
            }),
        }
    }
}

pub(crate) fn ranking_enabled() -> bool {
    std::env::var("RADIOBOX_ON_DEMAND_RANKING")
        .map(|v| {
            matches!(
                v.trim().to_lowercase().as_str(),
                "1" | "true" | "on" | "yes"
            )
        })
        .unwrap_or(false)
}

pub(crate) async fn execute(
    state: &Arc<ServerState>,
    tool: &str,
    name: &str,
    heard_text: Option<String>,
) -> Result<PlayOutcome, AppError> {
    let cfg = state.config.as_ref();

    // Race the resolver fetch against a short timer. Catalog short-circuit lands in
    // ~1s; the merged Tier 1 + Tier 3 path takes 5–15s. If the timer fires first,
    // announce "Searching" so the user knows the slow path is running.
    let fetch = resolve::fetch_candidates(cfg, name);
    tokio::pin!(fetch);
    let candidates = tokio::select! {
        result = &mut fetch => result,
        _ = tokio::time::sleep(SEARCHING_ANNOUNCE_AFTER) => {
            if let Some(tts) = state.tts_client.clone() {
                // Task-locals don't cross `tokio::spawn`, so capture this
                // turn's epoch (and the conversation handle) up-front and
                // re-check it inside the spawn: a turn that has already been
                // superseded must not announce "Searching" over a fresher
                // answer (single-response guarantee covers interstitials too,
                // not just the final answer).
                let turn_epoch = crate::conversation::current_turn_epoch();
                let conversation = state.conversation.clone();
                // wake-speaker-warmup: task-locals don't cross `tokio::spawn`
                // either, so capture non-wake eligibility up-front. A `/say` or
                // WhatsApp on-demand search after idle must warm the amp before
                // the "Searching" interstitial (which itself has no wake).
                let warmup_eligible = crate::conversation::warmup_eligible();
                let state_for_warmup = state.clone();
                tokio::spawn(async move {
                    if turn_epoch > 0 && turn_epoch < conversation.epoch().await {
                        tracing::debug!(
                            turn_epoch,
                            "searching announcement skipped: turn superseded before it could speak"
                        );
                        return;
                    }
                    let warmup = warmup_eligible && state_for_warmup.should_warmup_lead_in().await;
                    if let Err(err) = tts.speak_with_warmup("Searching", warmup).await {
                        tracing::debug!(?err, "TTS searching announcement failed");
                    }
                });
            }
            fetch.await
        }
    }
    .map_err(|err| map_resolve_error(tool, err))?;

    let thresholds = Thresholds::default();
    let decision = select(&candidates, &thresholds);

    // Every arm settles into one verdict. The `tracing::info!` calls below are a
    // queried contract — the NAS Loki/Grafana stack alerts and dashboards on these
    // exact `rank_path` values, field names and messages — so they are left exactly
    // where and as they were; only what the arms *return* changed.
    let verdict: ResolutionVerdict = match decision {
        RankDecision::DeterministicClear(i) => {
            let c = &candidates[i];
            tracing::info!(
                rank_path = "deterministic_clear",
                chosen_programme_id = %c.programme_id,
                chosen_title = %c.title,
                score = c.score_or_zero(),
                query = %name,
                "on-demand ranked: deterministic clear"
            );
            ResolutionVerdict::Confident(c.clone())
        }

        RankDecision::LowConfidence => {
            // Reserved for the empty-candidate-list case: the search found nothing,
            // so there is genuinely nothing to rank. A populated set that the LLM
            // declines is logged separately as `llm_none`.
            tracing::info!(
                rank_path = "low_confidence",
                query = %name,
                candidate_count = candidates.len(),
                "on-demand ranked: low confidence — empty candidate list"
            );
            ResolutionVerdict::Nothing
        }

        RankDecision::LlmNeeded {
            indices,
            below_min_plausible,
        } => {
            let subset: Vec<&Candidate> = indices.iter().map(|&i| &candidates[i]).collect();
            let titles: Vec<&str> = subset.iter().map(|c| c.title.as_str()).collect();
            let voice_cfg = VoiceConfig::default();

            let ranked = rank_candidates(name, &titles, &voice_cfg).await;
            let ollama_err = ranked.as_ref().err().map(|e| e.to_string());
            let llm_reason = match ranked.as_ref() {
                Ok(RankResult::Picked { reason, .. }) => reason.clone(),
                _ => None,
            };
            let (outcome, rank_path, no_opinion) =
                classify_llm_outcome(ranked, below_min_plausible);
            let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);

            match &outcome {
                LlmOutcome::Play(idx) => {
                    let c = subset[*idx];
                    // `confirm_trigger` is its own attribute, never a `rank_path`
                    // value: a phonetic confirm fires on turns where the ranker was
                    // alive and picked, and folding it into `rank_path` would move an
                    // LLM-branch success out of the ranker-health alert's denominator.
                    tracing::info!(
                        rank_path,
                        chosen_programme_id = %c.programme_id,
                        chosen_title = %c.title,
                        chosen_index = *idx,
                        below_min_plausible,
                        confirm_trigger = trigger
                            .map(ConfirmTrigger::as_str)
                            .unwrap_or(CONFIRM_TRIGGER_NONE),
                        llm_reason = ?llm_reason,
                        ollama_err = ?ollama_err,
                        query = %name,
                        "on-demand ranked: candidate selected"
                    );
                }
                LlmOutcome::Refuse => {
                    // A refusal plays nothing, so there is nothing to confirm and no
                    // `confirm_trigger` field on this event.
                    tracing::info!(
                        rank_path,
                        below_min_plausible,
                        ollama_err = ?ollama_err,
                        query = %name,
                        "on-demand ranked: refused as unknown_entity"
                    );
                }
            }

            verdict
        }
    };

    // Where the three verdicts become three outcomes. Group 4 is the first commit
    // in which they are not all the same thing: `Ambiguous` used to yield its
    // `pick` here (via `into_pick`) and play it.
    //
    // Note what does NOT happen on the `Ambiguous` arm: no `play_chosen`, no
    // `record_playback_envelope`, no `record_last_bbc`, no EQ change. Nothing is
    // played and no playback state moves, because the box has not been told yet
    // which programme it is being asked for.
    //
    // The `tracing::info!` above is unchanged and still reads "candidate
    // selected" on this path. That is deliberate: it records the SELECTION, which
    // did happen, and the NAS alerting rule and dashboards pin its exact shape
    // (task 3.4). Whether the selection was played unconfirmed is carried by
    // `confirm_trigger`, which is why that attribute is emitted on every one of
    // these lines.
    let chosen = match verdict {
        ResolutionVerdict::Confident(pick) => pick,
        ResolutionVerdict::Ambiguous { pick, alternatives } => {
            let offered = offered_shortlist(&pick, &alternatives);
            return Ok(PlayOutcome::Ask(AskUser {
                query: name.to_string(),
                offered,
            }));
        }
        // The single refusal site: both arms that used to `return Err` here
        // produced the identical `UnknownEntity` message, so collapsing them
        // changed no response body.
        ResolutionVerdict::Nothing => {
            return Err(AppError::UnknownEntity {
                tool: tool.to_string(),
                message: format!("No confident match for on-demand query: {name}"),
            })
        }
    };

    let envelope = resolve::play_chosen(cfg, &chosen)
        .await
        .map_err(|err| map_resolve_error(tool, err))?;

    record_playback_envelope(state, tool, &envelope).await;
    // Ranked on-demand is always BBC on-demand content.
    crate::http::record_last_bbc(
        state,
        &radiobox_common::types::ContentType::Audio,
        name,
        &envelope,
    )
    .await;

    // Best-effort: ranked on-demand is always BBC speech content.
    state
        .apply_content_eq(crate::eq::classify_bbc(
            name,
            crate::server::BbcContentKind::OnDemand,
        ))
        .await;

    Ok(PlayOutcome::Played(json!({
        "heard_text": heard_text,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "programme": name,
        "chosen_programme_id": chosen.programme_id,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, title: &str, score: f32) -> Candidate {
        Candidate {
            programme_id: id.to_string(),
            title: title.to_string(),
            href: format!("/sounds/play/{id}"),
            source: None,
            score: Some(score),
            phonetic: false,
        }
    }

    fn picked(index: usize) -> anyhow::Result<RankResult> {
        Ok(RankResult::Picked {
            index,
            reason: None,
        })
    }

    fn phonetic_candidate(id: &str, title: &str, score: f32) -> Candidate {
        Candidate {
            phonetic: true,
            ..candidate(id, title, score)
        }
    }

    #[test]
    fn llm_pick_is_played_as_llm_ranked() {
        let (outcome, path, no_opinion) = classify_llm_outcome(picked(2), false);
        assert_eq!(outcome, LlmOutcome::Play(2));
        assert_eq!(path, "llm_ranked");
        assert!(!no_opinion);
        // The flag does not change the outcome when the LLM actually picked.
        let (outcome, path, no_opinion) = classify_llm_outcome(picked(0), true);
        assert_eq!(outcome, LlmOutcome::Play(0));
        assert_eq!(path, "llm_ranked");
        assert!(!no_opinion);
    }

    #[test]
    fn llm_decline_refuses_as_llm_none() {
        let (outcome, path, no_opinion) = classify_llm_outcome(Ok(RankResult::NoMatch), false);
        assert_eq!(outcome, LlmOutcome::Refuse);
        assert_eq!(path, "llm_none");
        assert!(!no_opinion);
    }

    #[test]
    fn llm_malformed_refuses_as_llm_invalid() {
        let (outcome, path, no_opinion) = classify_llm_outcome(Ok(RankResult::Invalid), false);
        assert_eq!(outcome, LlmOutcome::Refuse);
        assert_eq!(path, "llm_invalid");
        assert!(!no_opinion);
    }

    #[test]
    fn ollama_unreachable_with_plausible_is_labelled_fallback_no_opinion() {
        // The rename. Same condition as the retired `fallback_deterministic`
        // (Ollama errored with something plausible), same pick, same membership of
        // the `log-aggregation` alert's failure set — only the remedy changed, and
        // the old name described the remedy rather than the fault.
        let (outcome, path, no_opinion) =
            classify_llm_outcome(Err(anyhow::anyhow!("connection refused")), false);
        assert_eq!(outcome, LlmOutcome::Play(0));
        assert_eq!(path, "fallback_no_opinion");
        assert!(no_opinion);
        assert_ne!(path, "fallback_deterministic");
    }

    #[test]
    fn ollama_unreachable_with_nothing_plausible_refuses_never_blind_plays() {
        let (outcome, path, no_opinion) = classify_llm_outcome(Err(anyhow::anyhow!("timeout")), true);
        assert_eq!(outcome, LlmOutcome::Refuse);
        assert_eq!(path, "fallback_low_confidence");
        assert!(!no_opinion);
    }

    // ── verdict mapping (resolution-verdict-and-confirm, group 2) ─────────────
    //
    // Group 2 is a pure refactor: `ResolutionVerdict` replaces the private
    // play-or-fail collapse without moving a single outcome. These tests assert
    // the mapping reproduces exactly what the old code did — every `LlmOutcome`
    // and (via `into_pick`) every `RankDecision` arm's play/refuse behaviour.

    #[test]
    fn llm_play_maps_to_a_confident_verdict_for_that_subset_index() {
        let a = candidate("m001n1q3", "PM", 0.8);
        let b = candidate("b000yyyy", "PM News", 0.7);
        let subset = vec![&a, &b];

        // Index 0 and index 1 both resolve against the SUBSET the ranker saw, not
        // the full candidate list — the off-by-one this refactor must not introduce.
        assert_eq!(
            verdict_for_outcome(&LlmOutcome::Play(0), &subset, false),
            (ResolutionVerdict::Confident(a.clone()), None)
        );
        assert_eq!(
            verdict_for_outcome(&LlmOutcome::Play(1), &subset, false),
            (ResolutionVerdict::Confident(b.clone()), None)
        );
    }

    #[test]
    fn llm_refuse_maps_to_nothing() {
        let a = candidate("m001n1q3", "PM", 0.8);
        let subset = vec![&a];
        assert_eq!(
            verdict_for_outcome(&LlmOutcome::Refuse, &subset, false),
            (ResolutionVerdict::Nothing, None)
        );
        // …and a refusal on the no-opinion arm cannot happen, but if the predicate
        // were ever widened it must still refuse rather than confirm: there is no
        // candidate to offer.
        assert_eq!(
            verdict_for_outcome(&LlmOutcome::Refuse, &subset, true),
            (ResolutionVerdict::Nothing, None)
        );
    }

    #[test]
    fn every_classified_llm_outcome_maps_to_todays_play_or_refuse() {
        // The full `classify_llm_outcome` matrix, carried through the verdict, must
        // reproduce today's behaviour candidate-for-candidate: the four playing
        // paths play the same candidate they played before, and the two refusing
        // paths still play nothing.
        let a = candidate("m001n1q3", "PM", 0.8);
        let b = candidate("b000yyyy", "PM News", 0.7);
        let subset = vec![&a, &b];

        let cases: Vec<(anyhow::Result<RankResult>, bool, &str, Option<&Candidate>)> = vec![
            (picked(1), false, "llm_ranked", Some(&b)),
            (Ok(RankResult::NoMatch), false, "llm_none", None),
            (Ok(RankResult::Invalid), false, "llm_invalid", None),
            (
                Err(anyhow::anyhow!("connection refused")),
                false,
                "fallback_no_opinion",
                Some(&a),
            ),
            (
                Err(anyhow::anyhow!("timeout")),
                true,
                "fallback_low_confidence",
                None,
            ),
        ];

        for (ranked, below_min_plausible, expected_path, expected_play) in cases {
            let (outcome, path, no_opinion) = classify_llm_outcome(ranked, below_min_plausible);
            assert_eq!(path, expected_path);
            let played = verdict_for_outcome(&outcome, &subset, no_opinion)
                .0
                .into_pick();
            assert_eq!(
                played.as_ref(),
                expected_play,
                "verdict changed the outcome on rank_path={expected_path}"
            );
        }
    }

    #[test]
    fn a_verdict_that_plays_nothing_is_the_only_refusal() {
        // `execute` refuses exactly when `into_pick()` is `None` — this is the
        // invariant that lets the two `return Err(UnknownEntity)` sites collapse
        // into one without changing which turns 404.
        assert!(ResolutionVerdict::Nothing.into_pick().is_none());
        assert!(ResolutionVerdict::Confident(candidate("b1", "One", 1.0))
            .into_pick()
            .is_some());
        assert!(ResolutionVerdict::Ambiguous {
            pick: candidate("b1", "One", 0.5),
            alternatives: vec![candidate("b2", "Two", 0.5)],
        }
        .into_pick()
        .is_some());
    }

    // ── the two no-opinion paths (resolution-verdict-and-confirm, group 3) ────
    //
    // Group 3 routes both to `Ambiguous` and labels *why*, while `Ambiguous`
    // still plays its `pick` — so the play decision is byte-identical and the
    // only new thing in the world is the `confirm_trigger` attribute in Loki.

    /// Every `rank_path` value the on-demand path may emit. `confirm_trigger`
    /// values must never join this set — see
    /// `confirm_trigger_is_orthogonal_to_rank_path`.
    const RANK_PATHS: [&str; 7] = [
        "deterministic_clear",
        "low_confidence",
        "llm_ranked",
        "llm_none",
        "llm_invalid",
        "fallback_no_opinion",
        "fallback_low_confidence",
    ];

    #[test]
    fn ollama_unreachable_with_a_plausible_candidate_is_ambiguous_no_opinion() {
        // Trigger 1. Nothing formed a judgement, so `subset[0]` is a guess, not an
        // opinion — but it still plays until group 4.
        let a = candidate("m001n1q3", "PM", 0.8);
        let b = candidate("b000yyyy", "PM News", 0.7);
        let subset = vec![&a, &b];

        let (outcome, rank_path, no_opinion) =
            classify_llm_outcome(Err(anyhow::anyhow!("connection refused")), false);
        assert_eq!(rank_path, "fallback_no_opinion");

        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, Some(ConfirmTrigger::NoOpinion));
        assert_eq!(trigger.map(ConfirmTrigger::as_str), Some("no_opinion"));
        assert_eq!(
            verdict,
            ResolutionVerdict::Ambiguous {
                pick: a.clone(),
                alternatives: vec![b.clone()],
            }
        );
        // …and it is still the same play as before the routing changed.
        assert_eq!(verdict.into_pick(), Some(a));
    }

    #[test]
    fn a_phonetic_pick_is_ambiguous_even_when_the_llm_chose_it() {
        // Trigger 2, and the case the whole `confirm_trigger`-is-not-a-`rank_path`
        // design exists for: the ranker was reached, answered and picked — an
        // LLM-branch SUCCESS — and the turn still wants confirming, because the
        // candidate was matched by sound (design D6).
        let a = candidate("b006qk11", "Less Ordinary", 0.5);
        let b = phonetic_candidate("p02nrss1", "More or Less", 0.5);
        let subset = vec![&a, &b];

        let (outcome, rank_path, no_opinion) = classify_llm_outcome(picked(1), false);
        assert_eq!(
            rank_path, "llm_ranked",
            "a phonetic confirm must NOT relabel a successful ranker turn"
        );
        assert!(!no_opinion);

        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, Some(ConfirmTrigger::Phonetic));
        assert_eq!(trigger.map(ConfirmTrigger::as_str), Some("phonetic"));
        assert_eq!(
            verdict,
            ResolutionVerdict::Ambiguous {
                pick: b.clone(),
                alternatives: vec![a.clone()],
            }
        );
        assert_eq!(verdict.into_pick(), Some(b));
    }

    #[test]
    fn a_phonetic_pick_on_the_fallback_path_reports_the_stronger_no_opinion_trigger() {
        // Both triggers apply: Ollama was unreachable AND `subset[0]` is phonetic.
        // `no_opinion` wins — it is the stronger statement, describing a turn in
        // which nothing formed a judgement at all.
        let a = phonetic_candidate("p02nrss1", "More or Less", 0.5);
        let b = candidate("b006qk11", "Less Ordinary", 0.45);
        let subset = vec![&a, &b];

        let (outcome, rank_path, no_opinion) =
            classify_llm_outcome(Err(anyhow::anyhow!("timeout")), false);
        assert_eq!(rank_path, "fallback_no_opinion");

        let (_, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, Some(ConfirmTrigger::NoOpinion));
    }

    #[test]
    fn a_non_phonetic_llm_pick_stays_confident_with_no_trigger() {
        // Regression for D1: the ranker's pick plays at any score, unconfirmed,
        // when the candidate was matched by tokens.
        let a = candidate("m001n1q3", "PM", 0.41);
        let b = candidate("b000yyyy", "PM News", 0.4);
        let subset = vec![&a, &b];

        let (outcome, rank_path, no_opinion) = classify_llm_outcome(picked(0), false);
        assert_eq!(rank_path, "llm_ranked");
        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, None);
        assert_eq!(verdict, ResolutionVerdict::Confident(a));
    }

    #[test]
    fn a_phonetic_candidate_the_ranker_did_not_pick_triggers_nothing() {
        // The trigger is a property of the CHOSEN candidate, not of the shortlist.
        // A sound-alike sitting unpicked in the subset must not make an otherwise
        // confident turn ask.
        let a = candidate("m001n1q3", "PM", 0.8);
        let b = phonetic_candidate("p02nrss1", "More or Less", 0.5);
        let subset = vec![&a, &b];

        let (outcome, _, no_opinion) = classify_llm_outcome(picked(0), false);
        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, None);
        assert_eq!(verdict, ResolutionVerdict::Confident(a));
    }

    #[test]
    fn refusing_paths_carry_no_confirm_trigger() {
        // `llm_none`, `llm_invalid` and `fallback_low_confidence` play nothing, so
        // there is nothing to confirm — a refusal must never be relabelled as an
        // ambiguity just because a phonetic candidate was in the subset.
        let a = phonetic_candidate("p02nrss1", "More or Less", 0.5);
        let subset = vec![&a];
        let refusals: Vec<(anyhow::Result<RankResult>, bool, &str)> = vec![
            (Ok(RankResult::NoMatch), false, "llm_none"),
            (Ok(RankResult::Invalid), false, "llm_invalid"),
            (
                Err(anyhow::anyhow!("timeout")),
                true,
                "fallback_low_confidence",
            ),
        ];
        for (ranked, below_min_plausible, expected_path) in refusals {
            let (outcome, path, no_opinion) = classify_llm_outcome(ranked, below_min_plausible);
            assert_eq!(path, expected_path);
            let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
            assert_eq!(verdict, ResolutionVerdict::Nothing);
            assert_eq!(trigger, None, "refusal on {expected_path} gained a trigger");
        }
    }

    #[test]
    fn confirm_trigger_is_orthogonal_to_rank_path() {
        // Task 3.5, stated as an invariant rather than as prose. Two claims:
        //
        // 1. No `confirm_trigger` value is a `rank_path` value. If a future change
        //    folds the trigger into `rank_path` (e.g. a `"phonetic_confirm"` label),
        //    it must add that member here, at which point the `log-aggregation`
        //    alert's failure/success sets — enumerated in SHALL text against exactly
        //    these seven — are provably out of date.
        // 2. A confirmed LLM pick still reads `rank_path: "llm_ranked"`. That turn
        //    is an LLM-branch SUCCESS for the ranker-health alert; relabelling it
        //    would remove it from the denominator without adding it to the
        //    numerator, biasing the rule toward firing under exactly the traffic
        //    that proves the ranker healthy.
        for trigger in [ConfirmTrigger::NoOpinion, ConfirmTrigger::Phonetic] {
            assert!(
                !RANK_PATHS.contains(&trigger.as_str()),
                "confirm_trigger {:?} leaked into the rank_path value set — the \
                 log-aggregation alert's ratio membership is specified over exactly \
                 {RANK_PATHS:?}",
                trigger.as_str()
            );
        }
        assert!(!RANK_PATHS.contains(&crate::ranking::CONFIRM_TRIGGER_NONE));

        let phonetic = phonetic_candidate("p02nrss1", "More or Less", 0.5);
        let subset = vec![&phonetic];
        let (outcome, rank_path, no_opinion) = classify_llm_outcome(picked(0), false);
        let (_, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, Some(ConfirmTrigger::Phonetic));
        assert_eq!(rank_path, "llm_ranked");
    }

    // ── the offered shortlist (group 4, task 4.2) ────────────────────────────
    //
    // Group 2's `alternatives` tests only proved order-in equals order-out,
    // because nothing constructed an `Ambiguous` on the live path yet. These
    // build the verdict the way `execute` does — `select` → `classify_llm_outcome`
    // → `verdict_for_outcome` — so what is pinned is the shape of the REAL
    // shortlist, not of a hand-written vector.

    fn thresholds() -> Thresholds {
        // Explicit, never `Thresholds::default()`: that reads env vars, and this
        // is asserting the shape of the shortlist, not the deployment's tuning.
        Thresholds {
            high_confidence: 0.9,
            min_plausible: 0.4,
            margin: 0.3,
        }
    }

    /// Run the live pipeline over `candidates` with the ranker unreachable (the
    /// no-opinion trigger) and return the offered shortlist.
    fn real_offered_shortlist(candidates: &[Candidate]) -> Vec<Candidate> {
        let RankDecision::LlmNeeded {
            indices,
            below_min_plausible,
        } = select(candidates, &thresholds())
        else {
            panic!("fixture must reach the LLM arm");
        };
        let subset: Vec<&Candidate> = indices.iter().map(|&i| &candidates[i]).collect();
        let (outcome, _, no_opinion) =
            classify_llm_outcome(Err(anyhow::anyhow!("connection refused")), below_min_plausible);
        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, Some(ConfirmTrigger::NoOpinion));
        let ResolutionVerdict::Ambiguous { pick, alternatives } = verdict else {
            panic!("the no-opinion path must be Ambiguous");
        };
        offered_shortlist(&pick, &alternatives)
    }

    #[test]
    fn the_offered_shortlist_is_score_descending_and_leads_with_the_pick() {
        // The resolver's list is deliberately NOT in score order here, so a test
        // that passed on insertion order alone would fail: `select` sorts, the
        // subset carries that order, and the offered list keeps it.
        let candidates = vec![
            candidate("b000gamma", "Gamma", 0.45),
            candidate("b000alpha", "Alpha", 0.8),
            candidate("b000beta", "Beta", 0.6),
        ];
        let offered = real_offered_shortlist(&candidates);
        let ids: Vec<&str> = offered.iter().map(|c| c.programme_id.as_str()).collect();
        assert_eq!(ids, vec!["b000alpha", "b000beta", "b000gamma"]);
        // Task 4.2's explicit decision, pinned: the pick IS offered, and it is
        // offered FIRST. `alternatives` is "the rest of the shortlist" and stays
        // pick-free — that is the right shape for the type — but the QUESTION put
        // to the user must include the thing the box was about to play, or the
        // user's most likely intent is the one answer they cannot give.
        // `content-resolution`'s scenario says the same: "offering the
        // highest-scoring one first".
        assert_eq!(offered[0].programme_id, "b000alpha");
    }

    #[test]
    fn the_offered_shortlist_is_bounded_so_the_question_can_be_asked_aloud() {
        // This is a SPOKEN closed question, read out in one breath and answered
        // from memory. Eight options is not a question, it is a recitation: by the
        // time the last is read the first is gone, and the round cannot be paged
        // (D3 — one confirm per turn). Three is the bound, and the bound is
        // load-bearing rather than tidy, so it is pinned.
        let candidates: Vec<Candidate> = (0..8)
            .map(|i| candidate(&format!("b00000{i}"), &format!("Show {i}"), 0.9 - 0.01 * i as f32))
            .collect();
        let offered = real_offered_shortlist(&candidates);
        assert_eq!(offered.len(), MAX_OFFERED);
        assert_eq!(MAX_OFFERED, 3);
        // The bound keeps the TOP of the list, never a tail slice.
        let ids: Vec<&str> = offered.iter().map(|c| c.programme_id.as_str()).collect();
        assert_eq!(ids, vec!["b000000", "b000001", "b000002"]);
    }

    #[test]
    fn the_offered_shortlist_never_offers_the_same_thing_twice_by_ear() {
        // The resolver dedupes by `programme_id`, which is NOT the same as being
        // unambiguous aloud: the podcast directory really does carry two entries
        // titled "More or Less" (the Radio 4 and World Service editions) under
        // different PIDs, and "did you mean More or Less, or More or Less?" is a
        // question with no answerable form. Dedupe on the spoken label, keeping
        // the higher-scoring one.
        let candidates = vec![
            candidate("p02nrss1", "More or Less", 0.6),
            candidate("w13xtvg9", "more or less", 0.55),
            candidate("b006qk11", "Less Ordinary", 0.5),
        ];
        let offered = real_offered_shortlist(&candidates);
        let ids: Vec<&str> = offered.iter().map(|c| c.programme_id.as_str()).collect();
        assert_eq!(ids, vec!["p02nrss1", "b006qk11"]);
    }

    #[test]
    fn the_offered_shortlist_dedupes_by_id_as_well_as_by_label() {
        // Belt to the label dedupe's braces: the id is what the decider validates
        // an `answer:<id>` against, so a repeated id is an ambiguous key even when
        // the labels differ.
        let pick = candidate("p02nrss1", "More or Less", 0.6);
        let alternatives = vec![
            candidate("p02nrss1", "More or Less (World Service)", 0.55),
            candidate("b006qk11", "Less Ordinary", 0.5),
        ];
        let offered = offered_shortlist(&pick, &alternatives);
        let ids: Vec<&str> = offered.iter().map(|c| c.programme_id.as_str()).collect();
        assert_eq!(ids, vec!["p02nrss1", "b006qk11"]);
    }

    #[test]
    fn a_lone_candidate_still_produces_an_answerable_question() {
        // The commonest confirm shape in practice: one plausible sound-alike and
        // nothing else. It must still be offered — an empty candidate list would
        // make the clarification unanswerable, and `PickFrom` is documented as
        // closed and candidate-BACKED.
        let candidates = vec![phonetic_candidate("p02nrss1", "More or Less", 0.5)];
        let RankDecision::LlmNeeded { indices, .. } = select(&candidates, &thresholds()) else {
            panic!("expected the LLM arm");
        };
        let subset: Vec<&Candidate> = indices.iter().map(|&i| &candidates[i]).collect();
        let (outcome, _, no_opinion) = classify_llm_outcome(picked(0), false);
        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion);
        assert_eq!(trigger, Some(ConfirmTrigger::Phonetic));
        let ResolutionVerdict::Ambiguous { pick, alternatives } = verdict else {
            panic!("a phonetic pick must be Ambiguous");
        };
        assert!(alternatives.is_empty());
        let offered = offered_shortlist(&pick, &alternatives);
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].programme_id, "p02nrss1");
    }

    #[test]
    fn group_3_changes_no_play_decision() {
        // The behaviour-preservation claim for the whole group, over the full
        // matrix crossed with the flag: whatever the trigger, `into_pick` yields
        // exactly the candidate the pre-group-3 code played.
        let plain = [
            candidate("m001n1q3", "PM", 0.8),
            candidate("b000yyyy", "PM News", 0.7),
        ];
        let flagged: Vec<Candidate> = plain
            .iter()
            .cloned()
            .map(|c| Candidate { phonetic: true, ..c })
            .collect();

        for set in [plain.to_vec(), flagged] {
            let subset: Vec<&Candidate> = set.iter().collect();
            let cases: Vec<(anyhow::Result<RankResult>, bool, Option<usize>)> = vec![
                (picked(1), false, Some(1)),
                (Ok(RankResult::NoMatch), false, None),
                (Ok(RankResult::Invalid), false, None),
                (Err(anyhow::anyhow!("connection refused")), false, Some(0)),
                (Err(anyhow::anyhow!("timeout")), true, None),
            ];
            for (ranked, below_min_plausible, expected_index) in cases {
                let (outcome, path, no_opinion) = classify_llm_outcome(ranked, below_min_plausible);
                let played = verdict_for_outcome(&outcome, &subset, no_opinion)
                    .0
                    .into_pick();
                assert_eq!(
                    played.as_ref(),
                    expected_index.map(|i| subset[i]),
                    "group 3 moved a play decision on rank_path={path}"
                );
            }
        }
    }
}
