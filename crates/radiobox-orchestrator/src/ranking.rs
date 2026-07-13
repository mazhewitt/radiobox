use serde::{Deserialize, Serialize};

/// A search result candidate returned by the resolver.
///
/// `source` is a server-side tier annotation set by the resolver's merged path
/// (Tier 1 catalog vs Tier 3 ARIA search). The orchestrator passes it back to
/// the resolver in /resolve/chosen and /play/chosen so playback can branch on
/// it (RSS for tier1, MediaSelector for tier3). It is intentionally NOT
/// surfaced to the ranker prompt — titles are titles.
///
/// `score` is the resolver's canonical deterministic score for the candidate
/// against the heard query (symmetric min token coverage, Unicode-aware,
/// single-token guarded). The orchestrator's threshold decisions consume it
/// verbatim — there is deliberately NO title-scoring or query-normalisation
/// implementation on this side (unify-candidate-scoring). It is optional so a
/// resolver deployed without scores degrades safely: a missing score reads as
/// 0.0, which lands below `MIN_PLAUSIBLE` and routes the set to the LLM ranker
/// instead of auto-playing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub programme_id: String,
    pub title: String,
    pub href: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
}

impl Candidate {
    /// The resolver-provided score, with a missing score reading as 0.0
    /// (below every threshold — never auto-played, always LLM-arbitrated).
    pub fn score_or_zero(&self) -> f32 {
        self.score.unwrap_or(0.0)
    }
}

/// Thresholds controlling ranking behaviour. Sourced from env vars at startup.
#[derive(Debug, Clone)]
pub struct Thresholds {
    /// Score above which a single candidate is taken without LLM (0.0–1.0).
    pub high_confidence: f32,
    /// Minimum score for a candidate to be considered plausible at all.
    pub min_plausible: f32,
    /// Required gap between the top and second scores for deterministic clear.
    pub margin: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            high_confidence: std::env::var("RADIOBOX_RANK_HIGH_CONFIDENCE")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.9),
            min_plausible: std::env::var("RADIOBOX_RANK_MIN_PLAUSIBLE")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.4),
            margin: std::env::var("RADIOBOX_RANK_MARGIN")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.3),
        }
    }
}

/// Outcome of the ranking decision.
#[derive(Debug, Clone, PartialEq)]
pub enum RankDecision {
    /// One candidate is clearly the best — use it without asking the LLM.
    DeterministicClear(usize),
    /// No single candidate is clearly best; send these candidates to the LLM.
    ///
    /// `below_min_plausible` is true when the set is the FULL candidate list sent
    /// because nothing cleared `MIN_PLAUSIBLE` (the deterministic score is weak, so
    /// the LLM arbitrates rather than the box refusing). It is false when the set is
    /// the plausible subset (≥1 candidate cleared the floor — the fast-path case).
    /// The on-demand path uses this to label `rank_path` and to decide the
    /// Ollama-unreachable fallback (deterministic first-pick vs refuse).
    LlmNeeded {
        indices: Vec<usize>,
        below_min_plausible: bool,
    },
    /// The candidate list was empty — nothing to choose from.
    LowConfidence,
}

/// Choose a candidate from the list given the resolver-provided scores,
/// returning a ranking decision. The orchestrator never recomputes scores;
/// `query` is not consulted here — thresholds apply to the payload scores.
pub fn select(candidates: &[Candidate], thresholds: &Thresholds) -> RankDecision {
    if candidates.is_empty() {
        return RankDecision::LowConfidence;
    }

    // Rank by the resolver-provided canonical score.
    let mut scored: Vec<(usize, f32)> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (i, c.score_or_zero()))
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let (top_idx, top_score) = scored[0];
    let second_score = scored.get(1).map(|&(_, s)| s).unwrap_or(0.0);

    // A single runaway winner is taken without consulting the LLM (fast path).
    if top_score >= thresholds.high_confidence && (top_score - second_score) >= thresholds.margin {
        return RankDecision::DeterministicClear(top_idx);
    }

    // The deterministic score is NOT a hard gate. When at least one candidate
    // clears MIN_PLAUSIBLE, send that plausible subset to the LLM (trims
    // obvious junk from the prompt). When NOTHING clears the floor — the episode
    // brand-only-title failure mode — send the full set rather than refusing, so
    // the LLM can still arbitrate. Only an empty list (handled above) refuses.
    let plausible: Vec<usize> = scored
        .iter()
        .filter(|&&(_, s)| s >= thresholds.min_plausible)
        .map(|&(i, _)| i)
        .collect();

    if plausible.is_empty() {
        RankDecision::LlmNeeded {
            indices: scored.iter().map(|&(i, _)| i).collect(),
            below_min_plausible: true,
        }
    } else {
        RankDecision::LlmNeeded {
            indices: plausible,
            below_min_plausible: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thresholds() -> Thresholds {
        Thresholds {
            high_confidence: 0.9,
            min_plausible: 0.4,
            margin: 0.3,
        }
    }

    fn candidate(id: &str, title: &str, score: f32) -> Candidate {
        Candidate {
            programme_id: id.to_string(),
            title: title.to_string(),
            href: format!("/sounds/play/{id}"),
            source: None,
            score: Some(score),
        }
    }

    // ── payload contract ──────────────────────────────────────────────────────

    #[test]
    fn candidate_without_score_deserialises_and_reads_as_zero() {
        // Rollout tolerance: a resolver deployed before the score field ships
        // must not break parsing, and its candidates must never auto-play.
        let c: Candidate = serde_json::from_str(
            r#"{ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/play/b006qnmr" }"#,
        )
        .expect("parse without score");
        assert_eq!(c.score, None);
        assert_eq!(c.score_or_zero(), 0.0);
    }

    #[test]
    fn candidate_score_round_trips() {
        let c: Candidate = serde_json::from_str(
            r#"{ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/play/b006qnmr", "score": 0.5 }"#,
        )
        .expect("parse with score");
        assert_eq!(c.score, Some(0.5));
        let json = serde_json::to_value(&c).expect("serialize");
        assert_eq!(json.get("score").and_then(|v| v.as_f64()), Some(0.5));
    }

    // ── select ────────────────────────────────────────────────────────────────

    #[test]
    fn select_deterministic_clear_on_exact_match() {
        // Resolver canonical scores: exact title 1.0, no overlap 0.0.
        let candidates = vec![
            candidate("b006qnmr", "Desert Island Discs", 1.0),
            candidate("b006qptc", "Today", 0.0),
        ];
        let decision = select(&candidates, &thresholds());
        assert_eq!(decision, RankDecision::DeterministicClear(0));
    }

    #[test]
    fn select_sends_full_set_to_llm_when_nothing_above_min_plausible() {
        // A non-empty set where every score is below MIN_PLAUSIBLE must reach
        // the LLM (full index set, flagged below_min_plausible), NOT be refused
        // as LowConfidence.
        let candidates = vec![
            candidate("b000001", "Saturday Kitchen", 0.0),
            candidate("b000002", "Gardeners Question Time", 0.0),
        ];
        let decision = select(&candidates, &thresholds());
        assert_eq!(
            decision,
            RankDecision::LlmNeeded {
                indices: vec![0, 1],
                below_min_plausible: true,
            }
        );
    }

    #[test]
    fn select_missing_scores_read_as_zero_and_never_auto_play() {
        // Deploy-ordering tolerance: candidates from a resolver that does not
        // yet send scores go to the LLM, never deterministic-clear.
        let candidates = vec![
            Candidate {
                programme_id: "b006qnmr".to_string(),
                title: "Desert Island Discs".to_string(),
                href: "/sounds/play/b006qnmr".to_string(),
                source: None,
                score: None,
            },
        ];
        let decision = select(&candidates, &thresholds());
        assert_eq!(
            decision,
            RankDecision::LlmNeeded {
                indices: vec![0],
                below_min_plausible: true,
            }
        );
    }

    #[test]
    fn select_plausible_subset_is_not_flagged_below_min_plausible() {
        // ≥1 candidate clears MIN_PLAUSIBLE → plausible subset to the LLM, and the
        // below_min_plausible flag is false (unchanged fast-path behaviour).
        let candidates = vec![
            candidate("b006qptc", "Today", 0.8),
            candidate("p002vsnk", "Today in Parliament", 0.7),
            candidate("b001xxxx", "Saturday Kitchen", 0.0),
        ];
        match select(&candidates, &thresholds()) {
            RankDecision::LlmNeeded {
                indices,
                below_min_plausible,
            } => {
                assert!(!below_min_plausible);
                assert!(indices.contains(&0));
                assert!(indices.contains(&1));
                assert!(!indices.contains(&2)); // Saturday Kitchen scores 0
            }
            other => panic!("expected LlmNeeded plausible subset, got {other:?}"),
        }
    }

    #[test]
    fn select_llm_needed_for_ambiguous_scores() {
        // Both plausible, neither has the MARGIN lead.
        let candidates = vec![
            candidate("b006qptc", "Today", 0.8),
            candidate("p002vsnk", "Today in Parliament", 0.7),
        ];
        let decision = select(&candidates, &thresholds());
        assert!(matches!(decision, RankDecision::LlmNeeded { .. }));
    }

    #[test]
    fn select_empty_candidates_returns_low_confidence() {
        let decision = select(&[], &thresholds());
        assert_eq!(decision, RankDecision::LowConfidence);
    }

    #[test]
    fn ten_years_after_brexit_regression_no_longer_refused() {
        // The live failure: BBC returned four "Politically" candidates and the box
        // refused (rank_path: low_confidence) because every title scored 0. Scores
        // below are the resolver's canonical symmetric values for the query
        // "Ten Years After Brexit 1. The Economy": the Economy episode covers all
        // six query tokens but carries one extra title token ("politically"), so
        // it scores 6/7 ≈ 0.857 — plausible but no longer a margin-clear
        // deterministic winner. The LLM arbitrates over the two episode
        // candidates, and crucially the set is NEVER refused.
        let candidates = vec![
            candidate("m002y10k", "Politically", 0.0),
            candidate(
                "m002xjkx",
                "Politically — Ten Years After Brexit — 1. The Economy",
                6.0 / 7.0,
            ),
            candidate("m00249zx", "More episodes of Politically", 0.0),
            candidate(
                "m002xjr4",
                "Politically — Ten Years After Brexit — 2. The Union",
                4.0 / 7.0,
            ),
        ];
        let decision = select(&candidates, &thresholds());
        // Both episodes clear MIN_PLAUSIBLE; the Economy episode ranks first in
        // the subset the LLM sees.
        assert_eq!(
            decision,
            RankDecision::LlmNeeded {
                indices: vec![1, 3],
                below_min_plausible: false,
            }
        );
        // The bug-recurrence guard: this populated set must never be refused.
        assert_ne!(decision, RankDecision::LowConfidence);
    }
}
