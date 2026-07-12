use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A search result candidate returned by the resolver.
///
/// `source` is a server-side tier annotation set by the resolver's merged path
/// (Tier 1 catalog vs Tier 3 ARIA search). The orchestrator passes it back to
/// the resolver in /resolve/chosen and /play/chosen so playback can branch on
/// it (RSS for tier1, MediaSelector for tier3). It is intentionally NOT
/// surfaced to the ranker prompt — titles are titles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub programme_id: String,
    pub title: String,
    pub href: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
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

// Stop words stripped before token overlap scoring.
static STOP_WORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "programme",
    "show",
    "podcast",
    "radio",
    "bbc",
    "series",
];

/// Normalise a string for scoring: lowercase, strip punctuation, drop stop words.
pub fn normalize(s: &str) -> String {
    let stop: HashSet<&str> = STOP_WORDS.iter().copied().collect();
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .filter(|t| !stop.contains(t))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Score a candidate title against a query using token overlap.
/// Returns a value in [0.0, 1.0] representing how many query tokens appear in the title.
pub fn score(query: &str, title: &str) -> f32 {
    let q_tokens: HashSet<String> = normalize(query)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    if q_tokens.is_empty() {
        return 0.0;
    }
    let t_tokens: HashSet<String> = normalize(title)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let matches = q_tokens.intersection(&t_tokens).count();
    matches as f32 / q_tokens.len() as f32
}

/// Choose a candidate from the list given the query, returning a ranking decision.
pub fn select(candidates: &[Candidate], query: &str, thresholds: &Thresholds) -> RankDecision {
    if candidates.is_empty() {
        return RankDecision::LowConfidence;
    }

    // Score all candidates
    let mut scored: Vec<(usize, f32)> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (i, score(query, &c.title)))
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let (top_idx, top_score) = scored[0];
    let second_score = scored.get(1).map(|&(_, s)| s).unwrap_or(0.0);

    // A single runaway winner is taken without consulting the LLM (fast path).
    if top_score >= thresholds.high_confidence && (top_score - second_score) >= thresholds.margin {
        return RankDecision::DeterministicClear(top_idx);
    }

    // The deterministic token-overlap score is NOT a hard gate. When at least one
    // candidate clears MIN_PLAUSIBLE, send that plausible subset to the LLM (trims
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

    // ── normalize ─────────────────────────────────────────────────────────────

    #[test]
    fn normalize_lowercases_and_strips_punctuation() {
        assert_eq!(normalize("Desert Island Discs!"), "desert island discs");
    }

    #[test]
    fn normalize_drops_stop_words() {
        assert_eq!(normalize("The Archers"), "archers");
        assert_eq!(normalize("A History of the World"), "history of world");
    }

    #[test]
    fn normalize_identical_after_normalisation() {
        assert_eq!(normalize("PM"), normalize("pm"));
    }

    // ── score ─────────────────────────────────────────────────────────────────

    #[test]
    fn score_identical_strings_returns_one() {
        assert!((score("Desert Island Discs", "Desert Island Discs") - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn score_the_x_vs_x_matches() {
        // "the archers" → normalises to "archers"; "The Archers" → "archers" → 1.0
        assert!((score("the archers", "The Archers") - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn score_multi_word_fuzzy() {
        // "desert island" (2 tokens) vs "Desert Island Discs" (2 of 2 match) → 1.0
        let s = score("desert island", "Desert Island Discs");
        assert!(s > 0.0);
    }

    #[test]
    fn score_single_token_pm() {
        let s = score("pm", "PM");
        assert!((s - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn score_no_overlap_returns_zero() {
        assert!((score("pm", "Saturday Kitchen")).abs() < f32::EPSILON);
    }

    // ── select ────────────────────────────────────────────────────────────────

    fn thresholds() -> Thresholds {
        Thresholds {
            high_confidence: 0.9,
            min_plausible: 0.4,
            margin: 0.3,
        }
    }

    fn candidate(id: &str, title: &str) -> Candidate {
        Candidate {
            programme_id: id.to_string(),
            title: title.to_string(),
            href: format!("/sounds/play/{id}"),
            source: None,
        }
    }

    #[test]
    fn select_deterministic_clear_on_exact_match() {
        let candidates = vec![
            candidate("b006qnmr", "Desert Island Discs"),
            candidate("b006qptc", "Today"),
        ];
        let decision = select(&candidates, "Desert Island Discs", &thresholds());
        assert_eq!(decision, RankDecision::DeterministicClear(0));
    }

    #[test]
    fn select_sends_full_set_to_llm_when_nothing_above_min_plausible() {
        // The Ten Years After Brexit failure mode: a non-empty set where every
        // title scores below MIN_PLAUSIBLE must reach the LLM (full index set,
        // flagged below_min_plausible), NOT be refused as LowConfidence.
        let candidates = vec![
            candidate("b000001", "Saturday Kitchen"),
            candidate("b000002", "Gardeners Question Time"),
        ];
        let decision = select(&candidates, "pm", &thresholds());
        assert_eq!(
            decision,
            RankDecision::LlmNeeded {
                indices: vec![0, 1],
                below_min_plausible: true,
            }
        );
    }

    #[test]
    fn select_plausible_subset_is_not_flagged_below_min_plausible() {
        // ≥1 candidate clears MIN_PLAUSIBLE → plausible subset to the LLM, and the
        // below_min_plausible flag is false (unchanged fast-path behaviour).
        let candidates = vec![
            candidate("b006qptc", "Today"),
            candidate("p002vsnk", "Today in Parliament"),
            candidate("b001xxxx", "Saturday Kitchen"),
        ];
        match select(&candidates, "today", &thresholds()) {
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
    fn select_llm_needed_for_ambiguous_query() {
        // "today" matches "Today" (1.0) and "Today in Parliament" (1.0 after stop-word norm);
        // both above min_plausible, neither has the MARGIN lead
        let candidates = vec![
            candidate("b006qptc", "Today"),
            candidate("p002vsnk", "Today in Parliament"),
            candidate("b001xxxx", "Saturday Kitchen"),
        ];
        let decision = select(&candidates, "today", &thresholds());
        assert!(matches!(decision, RankDecision::LlmNeeded { .. }));
    }

    #[test]
    fn select_empty_candidates_returns_low_confidence() {
        let decision = select(&[], "pm", &thresholds());
        assert_eq!(decision, RankDecision::LowConfidence);
    }

    #[test]
    fn ten_years_after_brexit_regression_no_longer_refused() {
        // The live failure: BBC returned four "Politically" candidates and the box
        // refused (rank_path: low_confidence) because every title scored 0. With the
        // resolver now producing episode-aware titles, the correct episode (m002xjkx)
        // is a deterministic clear winner — and crucially the set is NEVER refused.
        // href does not affect ranking (select() scores titles only); the episode
        // titles are exactly what the resolver's episode-aware parser now produces.
        let candidates = vec![
            candidate("m002y10k", "Politically"),
            candidate(
                "m002xjkx",
                "Politically — Ten Years After Brexit — 1. The Economy",
            ),
            candidate("m00249zx", "More episodes of Politically"),
            candidate(
                "m002xjr4",
                "Politically — Ten Years After Brexit — 2. The Union",
            ),
        ];
        let decision = select(
            &candidates,
            "Ten Years After Brexit 1. The Economy",
            &thresholds(),
        );
        // m002xjkx is index 1 and the deterministic clear winner.
        assert_eq!(decision, RankDecision::DeterministicClear(1));
        // The bug-recurrence guard: this populated set must never be refused.
        assert_ne!(decision, RankDecision::LowConfidence);
    }
}
