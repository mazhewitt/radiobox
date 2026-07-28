use std::sync::Arc;
use std::time::Duration;

use radiobox_voice::ranker::{rank_candidates, RankResult};
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};

use crate::http::{map_resolve_error, record_playback_envelope, AppError};
use crate::ranking::{select, Candidate, RankDecision, ResolutionVerdict, Thresholds};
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
/// - Ollama unreachable but ≥1 candidate cleared `MIN_PLAUSIBLE` → play the
///   highest-scoring deterministic candidate, `subset[0]` (`fallback_deterministic`).
pub(crate) fn classify_llm_outcome(
    ranked: anyhow::Result<RankResult>,
    below_min_plausible: bool,
) -> (LlmOutcome, &'static str) {
    match ranked {
        Ok(RankResult::Picked { index, .. }) => (LlmOutcome::Play(index), "llm_ranked"),
        Ok(RankResult::NoMatch) => (LlmOutcome::Refuse, "llm_none"),
        Ok(RankResult::Invalid) => (LlmOutcome::Refuse, "llm_invalid"),
        Err(_) if below_min_plausible => (LlmOutcome::Refuse, "fallback_low_confidence"),
        Err(_) => (LlmOutcome::Play(0), "fallback_deterministic"),
    }
}

/// Pure mapping from a settled ranker outcome to a [`ResolutionVerdict`], over the
/// subset the ranker was actually shown (so `Play(idx)` indexes `subset`, never the
/// full candidate list).
///
/// It constructs no `Ambiguous` verdict. That is group 2's whole safety property:
/// the two no-opinion paths are still labelled only by `classify_llm_outcome`'s
/// `rank_path`, and group 3 is the single place where routing changes. Adding the
/// routing here would mean choosing the trigger predicate twice, in two commits, with
/// only the second one's tests to catch a difference.
pub(crate) fn verdict_for_outcome(
    outcome: &LlmOutcome,
    subset: &[&Candidate],
) -> ResolutionVerdict {
    match outcome {
        LlmOutcome::Play(idx) => ResolutionVerdict::Confident(subset[*idx].clone()),
        LlmOutcome::Refuse => ResolutionVerdict::Nothing,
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
) -> Result<Value, AppError> {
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
            let (outcome, rank_path) = classify_llm_outcome(ranked, below_min_plausible);

            match &outcome {
                LlmOutcome::Play(idx) => {
                    let c = subset[*idx];
                    tracing::info!(
                        rank_path,
                        chosen_programme_id = %c.programme_id,
                        chosen_title = %c.title,
                        chosen_index = *idx,
                        below_min_plausible,
                        llm_reason = ?llm_reason,
                        ollama_err = ?ollama_err,
                        query = %name,
                        "on-demand ranked: candidate selected"
                    );
                }
                LlmOutcome::Refuse => {
                    tracing::info!(
                        rank_path,
                        below_min_plausible,
                        ollama_err = ?ollama_err,
                        query = %name,
                        "on-demand ranked: refused as unknown_entity"
                    );
                }
            }

            verdict_for_outcome(&outcome, &subset)
        }
    };

    // The single refusal site: both arms that used to `return Err` here produced the
    // identical `UnknownEntity` message, so collapsing them changes no response body.
    let Some(chosen) = verdict.into_pick() else {
        return Err(AppError::UnknownEntity {
            tool: tool.to_string(),
            message: format!("No confident match for on-demand query: {name}"),
        });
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

    Ok(json!({
        "heard_text": heard_text,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "programme": name,
        "chosen_programme_id": chosen.programme_id,
    }))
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

    #[test]
    fn llm_pick_is_played_as_llm_ranked() {
        let (outcome, path) = classify_llm_outcome(picked(2), false);
        assert_eq!(outcome, LlmOutcome::Play(2));
        assert_eq!(path, "llm_ranked");
        // The flag does not change the outcome when the LLM actually picked.
        let (outcome, path) = classify_llm_outcome(picked(0), true);
        assert_eq!(outcome, LlmOutcome::Play(0));
        assert_eq!(path, "llm_ranked");
    }

    #[test]
    fn llm_decline_refuses_as_llm_none() {
        let (outcome, path) = classify_llm_outcome(Ok(RankResult::NoMatch), false);
        assert_eq!(outcome, LlmOutcome::Refuse);
        assert_eq!(path, "llm_none");
    }

    #[test]
    fn llm_malformed_refuses_as_llm_invalid() {
        let (outcome, path) = classify_llm_outcome(Ok(RankResult::Invalid), false);
        assert_eq!(outcome, LlmOutcome::Refuse);
        assert_eq!(path, "llm_invalid");
    }

    #[test]
    fn ollama_unreachable_with_plausible_falls_back_to_top_deterministic() {
        let (outcome, path) =
            classify_llm_outcome(Err(anyhow::anyhow!("connection refused")), false);
        assert_eq!(outcome, LlmOutcome::Play(0));
        assert_eq!(path, "fallback_deterministic");
    }

    #[test]
    fn ollama_unreachable_with_nothing_plausible_refuses_never_blind_plays() {
        let (outcome, path) = classify_llm_outcome(Err(anyhow::anyhow!("timeout")), true);
        assert_eq!(outcome, LlmOutcome::Refuse);
        assert_eq!(path, "fallback_low_confidence");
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
            verdict_for_outcome(&LlmOutcome::Play(0), &subset),
            ResolutionVerdict::Confident(a.clone())
        );
        assert_eq!(
            verdict_for_outcome(&LlmOutcome::Play(1), &subset),
            ResolutionVerdict::Confident(b.clone())
        );
    }

    #[test]
    fn llm_refuse_maps_to_nothing() {
        let a = candidate("m001n1q3", "PM", 0.8);
        let subset = vec![&a];
        assert_eq!(
            verdict_for_outcome(&LlmOutcome::Refuse, &subset),
            ResolutionVerdict::Nothing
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
                "fallback_deterministic",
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
            let (outcome, path) = classify_llm_outcome(ranked, below_min_plausible);
            assert_eq!(path, expected_path);
            let played = verdict_for_outcome(&outcome, &subset).into_pick();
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
}
