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
///
/// `phonetic` is the resolver's record of *how* the match was made: true when the
/// candidate was contributed by a Double Metaphone pass rather than by token
/// overlap, on either lookup leg. It carries design D6's promise that a
/// sound-alike never auto-plays across the service boundary — the resolver already
/// keeps such a candidate below `HIGH_CONFIDENCE`, which stops it short-circuiting
/// but does not stop it being *played*. It has the same deploy-ordering property
/// `score` has, achieved more directly: `#[serde(default)]` on a `bool` reads a
/// missing field as `false`, so an older resolver's candidates keep today's
/// behaviour rather than confirming on every turn.
///
/// It MUST NOT be surfaced to the ranker prompt — the ranker judges titles, and
/// telling it "this one was a mishearing" would leak the confirmation policy into
/// the ranking decision. As of group 3 the flag has a real reader
/// ([`crate::on_demand::verdict_for_outcome`]), so that guarantee is no longer
/// vacuous and is pinned by an end-to-end test that captures the request body the
/// orchestrator actually sends to Ollama
/// (`level4_http_e2e::ranker_prompt_never_mentions_the_phonetic_flag`), modelled on
/// the shipped sibling clause for the `source` tier annotation.
///
/// It is skipped on serialisation when false, which matters because the
/// orchestrator posts the whole candidate back to `/resolve/chosen` and
/// `/play/chosen`, whose Fastify body schemas are `additionalProperties: false`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub programme_id: String,
    pub title: String,
    pub href: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub phonetic: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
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

/// What resolution concluded about a query, once every arm of the decision has
/// settled — including the LLM ranker's answer, or its absence.
///
/// This is deliberately one type rather than three private play-or-fail collapses,
/// because "ask when unsure" is one behaviour: `RankDecision` says *how* the choice
/// was made, and this says *what the box now believes*. Ranking and confirmation are
/// different questions and the `rank_path` log label stays the answer to the first.
///
/// `Ambiguous` is the branch that does not exist yet. As of group 3 it IS
/// constructed on the live path — the two no-opinion paths (Ollama unreachable with
/// a plausible candidate; a chosen candidate carrying `phonetic: true`) route onto
/// it — but it still **plays its `pick`**, so the routing lands without moving a
/// single outcome. What it buys is the [`ConfirmTrigger`] attribute in the logs, and
/// therefore the trigger-rate measurement in Loki. Group 4 is where it stops playing
/// and starts asking.
///
/// `alternatives` is the rest of the shortlist the ranker saw — already ordered
/// score-descending and deduped by the resolver — kept in that order because group 4
/// maps it straight onto `Clarification.candidates` (`programme_id` → `id`, `title` →
/// `label`). Nothing new is fetched to build it.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolutionVerdict {
    /// One candidate, and the box has a positive opinion about it. Plays.
    Confident(Candidate),
    /// A best guess the box has no positive opinion about, plus the rest of the
    /// shortlist to offer. Plays its `pick` until group 4; asks after it.
    Ambiguous {
        pick: Candidate,
        alternatives: Vec<Candidate>,
    },
    /// Nothing to play — the caller refuses as `unknown_entity`.
    Nothing,
}

/// Why a turn concluded it has no positive opinion about the candidate it would
/// otherwise play — i.e. why it will (from group 4) ask before playing.
///
/// This is deliberately **not** a `rank_path` value, and that is load-bearing rather
/// than tidy-minded. `rank_path` answers "how did ranking go?" and the
/// `log-aggregation` ranker-failure alert computes a ratio over exactly five of its
/// values. [`ConfirmTrigger::Phonetic`] fires on turns where the ranker was reached,
/// answered and picked — `rank_path: "llm_ranked"`, an LLM-branch *success*. Folding
/// the trigger into `rank_path` would move such a turn out of that alert's
/// denominator without adding it to the numerator, biasing a ranker-health rule
/// toward firing under exactly the traffic that proves the ranker healthy, as a side
/// effect of a change with nothing to do with ranker health. So the two dimensions
/// are logged as two attributes and the alert reads only the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmTrigger {
    /// The LLM ranker call errored while at least one candidate cleared
    /// `MIN_PLAUSIBLE`: no opinion was ever formed. Logged with
    /// `rank_path: "fallback_no_opinion"` — the rename of `fallback_deterministic`,
    /// same condition, same membership of the alert's failure set.
    NoOpinion,
    /// The candidate that would be played carries `phonetic: true` — it was matched
    /// by sound, not by tokens (design D6). Fires on whichever path selected it,
    /// leaving `rank_path` at whatever that path produced.
    Phonetic,
}

impl ConfirmTrigger {
    /// The `confirm_trigger` log value. These strings are disjoint from every
    /// `rank_path` value by construction, and a test asserts it.
    pub fn as_str(self) -> &'static str {
        match self {
            ConfirmTrigger::NoOpinion => "no_opinion",
            ConfirmTrigger::Phonetic => "phonetic",
        }
    }
}

/// The `confirm_trigger` value logged when no confirmation trigger applies.
///
/// The attribute is emitted on every "candidate selected" line rather than only on
/// confirmed ones, so the event keeps a fixed field shape (which is what the
/// contiguous-substring log contract pins) and so the Loki value set stays closed:
/// `no_opinion | phonetic | none`.
pub const CONFIRM_TRIGGER_NONE: &str = "none";

impl ResolutionVerdict {
    /// The candidate this verdict plays, or `None` to refuse.
    ///
    /// `Ambiguous` yields its `pick`: through group 3 the verdict layer is
    /// observability only, so an ambiguous turn must remain byte-identical at the
    /// play site to the blind play it replaces. Group 4 changes this call site, not
    /// this method.
    pub fn into_pick(self) -> Option<Candidate> {
        match self {
            ResolutionVerdict::Confident(pick) => Some(pick),
            ResolutionVerdict::Ambiguous { pick, .. } => Some(pick),
            ResolutionVerdict::Nothing => None,
        }
    }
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
            phonetic: false,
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

    // ── the `phonetic` flag (resolution-verdict-and-confirm, group 1) ─────────

    #[test]
    fn candidate_without_phonetic_deserialises_as_false() {
        // Deploy-ordering tolerance, same property `score_or_zero` has: an older
        // resolver sends no `phonetic`, and its candidates must read as "matched
        // by tokens" — the safe, unchanged behaviour — not as sound-alikes that
        // would (once group 3+ lands) confirm on every single turn.
        let c: Candidate = serde_json::from_str(
            r#"{ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/play/b006qnmr" }"#,
        )
        .expect("parse without phonetic");
        assert!(!c.phonetic);
    }

    #[test]
    fn candidate_phonetic_round_trips() {
        let c: Candidate = serde_json::from_str(
            r#"{ "programme_id": "p02nrss1", "title": "More or Less", "href": "/sounds/brand/p02nrss1", "phonetic": true }"#,
        )
        .expect("parse with phonetic");
        assert!(c.phonetic);
        let json = serde_json::to_value(&c).expect("serialize");
        assert_eq!(json.get("phonetic").and_then(|v| v.as_bool()), Some(true));
    }

    #[test]
    fn candidate_phonetic_false_is_not_serialised() {
        // The orchestrator posts the WHOLE candidate back to the resolver's
        // /resolve/chosen and /play/chosen, and both bodies are
        // `additionalProperties: false`. Omitting the field when it is false —
        // which is the overwhelming majority of candidates, and every candidate
        // from an older resolver — means a new orchestrator talking to an old
        // resolver is byte-identical on the wire for all of them, so the deploy
        // order is not load-bearing for the common case.
        let c: Candidate = serde_json::from_str(
            r#"{ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/play/b006qnmr", "phonetic": false }"#,
        )
        .expect("parse with phonetic false");
        assert!(!c.phonetic);
        let json = serde_json::to_value(&c).expect("serialize");
        assert!(json.get("phonetic").is_none());
        // …and it survives the omission: absent reads back as false.
        let round_tripped: Candidate = serde_json::from_value(json).expect("reparse");
        assert!(!round_tripped.phonetic);
    }

    #[test]
    fn candidate_with_unknown_fields_still_deserialises() {
        // The other direction of the same rollout window: an OLD orchestrator
        // meeting a NEW resolver's payload must ignore the extra field rather
        // than fail to parse. `deny_unknown_fields` appears nowhere in `crates/`,
        // and this test is what keeps it that way on this struct.
        let c: Candidate = serde_json::from_str(
            r#"{ "programme_id": "b006qnmr", "title": "Desert Island Discs", "href": "/sounds/play/b006qnmr", "phonetic": true, "a_field_from_the_future": 42 }"#,
        )
        .expect("parse with unknown field");
        assert_eq!(c.programme_id, "b006qnmr");
    }

    #[test]
    fn phonetic_flag_changes_no_ranking_decision() {
        // Group 1 is INERT by design, and this is the test that makes it safe to
        // land ahead of the rest: flipping the flag must not move a single play
        // decision. `select` is the whole of the deterministic decision, and
        // `classify_llm_outcome` (the LLM/fallback half) does not take candidates
        // at all — it cannot read the flag even in principle. Both halves are
        // therefore provably untouched until group 3 wires the flag in.
        let plain = vec![
            candidate("b006qnmr", "Desert Island Discs", 1.0),
            candidate("b006qptc", "Today", 0.0),
        ];
        let flagged: Vec<Candidate> = plain
            .iter()
            .cloned()
            .map(|c| Candidate { phonetic: true, ..c })
            .collect();

        assert_eq!(
            select(&plain, &thresholds()),
            select(&flagged, &thresholds()),
        );

        // And the mid-band case, where a phonetic hit actually lives.
        let mid = vec![
            candidate("p02nrss1", "More or Less", 0.5),
            candidate("b006qk11", "Less Ordinary", 0.5),
        ];
        let mid_flagged: Vec<Candidate> = mid
            .iter()
            .cloned()
            .map(|c| Candidate { phonetic: true, ..c })
            .collect();
        assert_eq!(select(&mid, &thresholds()), select(&mid_flagged, &thresholds()));
    }

    // ── the resolution verdict (resolution-verdict-and-confirm, group 2) ──────

    #[test]
    fn confident_verdict_plays_its_pick() {
        let pick = candidate("b006qnmr", "Desert Island Discs", 1.0);
        let verdict = ResolutionVerdict::Confident(pick.clone());
        assert_eq!(verdict.into_pick(), Some(pick));
    }

    #[test]
    fn nothing_verdict_plays_nothing() {
        assert_eq!(ResolutionVerdict::Nothing.into_pick(), None);
    }

    #[test]
    fn ambiguous_verdict_still_plays_its_pick_at_group_2() {
        // This is the whole behavioural claim of group 2's `Ambiguous`: the type
        // exists and carries the shortlist, but the branch does not. Until group 4
        // builds the `PickFrom`, an `Ambiguous` verdict must be indistinguishable
        // from a `Confident` one at the play site — otherwise introducing the type
        // would itself change behaviour. The live path does not construct
        // `Ambiguous` yet (group 3 routes the two no-opinion paths to it), so this
        // test is the only thing pinning that promise.
        let pick = candidate("p02nrss1", "More or Less", 0.5);
        let alternatives = vec![
            candidate("b006qk11", "Less Ordinary", 0.5),
            candidate("b006qptc", "Moral Maze", 0.4),
        ];
        let verdict = ResolutionVerdict::Ambiguous {
            pick: pick.clone(),
            alternatives: alternatives.clone(),
        };
        assert_eq!(verdict.into_pick(), Some(pick));
    }

    #[test]
    fn ambiguous_alternatives_keep_the_shortlist_order_group_4_needs() {
        // `alternatives` is the rest of the subset the ranker saw — already ordered
        // score-descending, deduped — because group 4 maps it straight onto
        // `Clarification.candidates` (`programme_id` → `id`, `title` → `label`).
        // Pinning the order here means group 4 can rely on it without re-sorting.
        let alternatives = vec![
            candidate("b006qk11", "Less Ordinary", 0.5),
            candidate("b006qptc", "Moral Maze", 0.4),
        ];
        let verdict = ResolutionVerdict::Ambiguous {
            pick: candidate("p02nrss1", "More or Less", 0.5),
            alternatives: alternatives.clone(),
        };
        match verdict {
            ResolutionVerdict::Ambiguous {
                alternatives: got, ..
            } => {
                let labels: Vec<&str> = got.iter().map(|c| c.title.as_str()).collect();
                assert_eq!(labels, vec!["Less Ordinary", "Moral Maze"]);
                let ids: Vec<&str> = got.iter().map(|c| c.programme_id.as_str()).collect();
                assert_eq!(ids, vec!["b006qk11", "b006qptc"]);
                assert_eq!(got, alternatives);
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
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
                phonetic: false,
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
