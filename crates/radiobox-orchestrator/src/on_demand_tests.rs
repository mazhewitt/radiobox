//! Tests for `on_demand.rs`, split out of the source file so the 800-line
//! tripwire measures production code. Declared from the parent with
//! `#[path]`, so it stays a child module and `use super::*` reaches the
//! private items under test unchanged.

use super::*;
use crate::ranker_bands::RankerBands;
use crate::ranking::Thresholds;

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
        confidence: None,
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
    let (outcome, path, no_opinion, unsure) =
        classify_llm_outcome(picked(2), false, &RankerBands::default());
    assert_eq!(outcome, LlmOutcome::Play(2));
    assert_eq!(path, "llm_ranked");
    assert!(!no_opinion);
    assert!(!unsure);
    // The flag does not change the outcome when the LLM actually picked.
    let (outcome, path, no_opinion, unsure) =
        classify_llm_outcome(picked(0), true, &RankerBands::default());
    assert_eq!(outcome, LlmOutcome::Play(0));
    assert_eq!(path, "llm_ranked");
    assert!(!no_opinion);
    assert!(!unsure);
}

// spec: content-resolution/llm-returns-no-confident-match
#[test]
fn llm_decline_refuses_as_llm_none() {
    let (outcome, path, no_opinion, unsure) = classify_llm_outcome(
        Ok(RankResult::NoMatch { confidence: None }),
        false,
        &RankerBands::default(),
    );
    assert_eq!(outcome, LlmOutcome::Refuse);
    assert_eq!(path, "llm_none");
    assert!(!no_opinion);
    assert!(!unsure);
}

// spec: content-resolution/llm-returns-no-confident-match
#[test]
fn llm_malformed_refuses_as_llm_invalid() {
    let (outcome, path, no_opinion, unsure) =
        classify_llm_outcome(Ok(RankResult::Invalid), false, &RankerBands::default());
    assert_eq!(outcome, LlmOutcome::Refuse);
    assert_eq!(path, "llm_invalid");
    assert!(!no_opinion);
    assert!(!unsure);
}

#[test]
fn ollama_unreachable_with_plausible_is_labelled_fallback_no_opinion() {
    // The rename. Same condition as the retired `fallback_deterministic`
    // (Ollama errored with something plausible), same pick, same membership of
    // the `log-aggregation` alert's failure set — only the remedy changed, and
    // the old name described the remedy rather than the fault.
    let (outcome, path, no_opinion, unsure) = classify_llm_outcome(
        Err(anyhow::anyhow!("connection refused")),
        false,
        &RankerBands::default(),
    );
    assert_eq!(outcome, LlmOutcome::Play(0));
    assert_eq!(path, "fallback_no_opinion");
    assert!(no_opinion);
    assert!(!unsure);
    assert_ne!(path, "fallback_deterministic");
}

#[test]
fn ollama_unreachable_with_nothing_plausible_refuses_never_blind_plays() {
    let (outcome, path, no_opinion, unsure) = classify_llm_outcome(
        Err(anyhow::anyhow!("timeout")),
        true,
        &RankerBands::default(),
    );
    assert_eq!(outcome, LlmOutcome::Refuse);
    assert_eq!(path, "fallback_low_confidence");
    assert!(!no_opinion);
    assert!(!unsure);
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
        verdict_for_outcome(&LlmOutcome::Play(0), &subset, false, false),
        (ResolutionVerdict::Confident(a.clone()), None)
    );
    assert_eq!(
        verdict_for_outcome(&LlmOutcome::Play(1), &subset, false, false),
        (ResolutionVerdict::Confident(b.clone()), None)
    );
}

#[test]
fn llm_refuse_maps_to_nothing() {
    let a = candidate("m001n1q3", "PM", 0.8);
    let subset = vec![&a];
    assert_eq!(
        verdict_for_outcome(&LlmOutcome::Refuse, &subset, false, false),
        (ResolutionVerdict::Nothing, None)
    );
    // …and a refusal on the no-opinion arm cannot happen, but if the predicate
    // were ever widened it must still refuse rather than confirm: there is no
    // candidate to offer.
    assert_eq!(
        verdict_for_outcome(&LlmOutcome::Refuse, &subset, true, false),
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
        (
            Ok(RankResult::NoMatch { confidence: None }),
            false,
            "llm_none",
            None,
        ),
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
        let (outcome, path, no_opinion, unsure) =
            classify_llm_outcome(ranked, below_min_plausible, &RankerBands::default());
        assert_eq!(path, expected_path);
        let played = verdict_for_outcome(&outcome, &subset, no_opinion, unsure)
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

// spec: content-resolution/ollama-unreachable-with-a-plausible-candidate-asks-instead-of-playing
#[test]
fn ollama_unreachable_with_a_plausible_candidate_is_ambiguous_no_opinion() {
    // Trigger 1. Nothing formed a judgement, so `subset[0]` is a guess, not an
    // opinion — but it still plays until group 4.
    let a = candidate("m001n1q3", "PM", 0.8);
    let b = candidate("b000yyyy", "PM News", 0.7);
    let subset = vec![&a, &b];

    let (outcome, rank_path, no_opinion, unsure) = classify_llm_outcome(
        Err(anyhow::anyhow!("connection refused")),
        false,
        &RankerBands::default(),
    );
    assert_eq!(rank_path, "fallback_no_opinion");

    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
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

// spec: content-resolution/a-sound-alike-is-never-played-without-a-spoken-yes
#[test]
fn a_phonetic_pick_is_ambiguous_even_when_the_llm_chose_it() {
    // Trigger 2, and the case the whole `confirm_trigger`-is-not-a-`rank_path`
    // design exists for: the ranker was reached, answered and picked — an
    // LLM-branch SUCCESS — and the turn still wants confirming, because the
    // candidate was matched by sound (design D6).
    let a = candidate("b006qk11", "Less Ordinary", 0.5);
    let b = phonetic_candidate("p02nrss1", "More or Less", 0.5);
    let subset = vec![&a, &b];

    let (outcome, rank_path, no_opinion, unsure) =
        classify_llm_outcome(picked(1), false, &RankerBands::default());
    assert_eq!(
        rank_path, "llm_ranked",
        "a phonetic confirm must NOT relabel a successful ranker turn"
    );
    assert!(!no_opinion);
    assert!(!unsure);

    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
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

    let (outcome, rank_path, no_opinion, unsure) = classify_llm_outcome(
        Err(anyhow::anyhow!("timeout")),
        false,
        &RankerBands::default(),
    );
    assert_eq!(rank_path, "fallback_no_opinion");

    let (_, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
    assert_eq!(trigger, Some(ConfirmTrigger::NoOpinion));
}

// spec: content-resolution/the-ranker-s-pick-plays-at-any-score
#[test]
fn a_non_phonetic_llm_pick_stays_confident_with_no_trigger() {
    // Regression for D1: the ranker's pick plays at any score, unconfirmed,
    // when the candidate was matched by tokens.
    let a = candidate("m001n1q3", "PM", 0.41);
    let b = candidate("b000yyyy", "PM News", 0.4);
    let subset = vec![&a, &b];

    let (outcome, rank_path, no_opinion, unsure) =
        classify_llm_outcome(picked(0), false, &RankerBands::default());
    assert_eq!(rank_path, "llm_ranked");
    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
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

    let (outcome, _, no_opinion, unsure) =
        classify_llm_outcome(picked(0), false, &RankerBands::default());
    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
    assert_eq!(trigger, None);
    assert_eq!(verdict, ResolutionVerdict::Confident(a));
}

// spec: content-resolution/the-confirmation-trigger-is-logged-as-its-own-attribute-with-a-closed-value-set
#[test]
fn refusing_paths_carry_no_confirm_trigger() {
    // `llm_none`, `llm_invalid` and `fallback_low_confidence` play nothing, so
    // there is nothing to confirm — a refusal must never be relabelled as an
    // ambiguity just because a phonetic candidate was in the subset.
    let a = phonetic_candidate("p02nrss1", "More or Less", 0.5);
    let subset = vec![&a];
    let refusals: Vec<(anyhow::Result<RankResult>, bool, &str)> = vec![
        (
            Ok(RankResult::NoMatch { confidence: None }),
            false,
            "llm_none",
        ),
        (Ok(RankResult::Invalid), false, "llm_invalid"),
        (
            Err(anyhow::anyhow!("timeout")),
            true,
            "fallback_low_confidence",
        ),
    ];
    for (ranked, below_min_plausible, expected_path) in refusals {
        let (outcome, path, no_opinion, unsure) =
            classify_llm_outcome(ranked, below_min_plausible, &RankerBands::default());
        assert_eq!(path, expected_path);
        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
        assert_eq!(verdict, ResolutionVerdict::Nothing);
        assert_eq!(trigger, None, "refusal on {expected_path} gained a trigger");
    }
}

// spec: content-resolution/the-confirmation-trigger-is-logged-as-its-own-attribute-with-a-closed-value-set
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
    for trigger in [
        ConfirmTrigger::NoOpinion,
        ConfirmTrigger::Phonetic,
        ConfirmTrigger::Unsure,
    ] {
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
    let (outcome, rank_path, no_opinion, unsure) =
        classify_llm_outcome(picked(0), false, &RankerBands::default());
    let (_, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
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
    // Explicit, never the deployed `Config.subsystems.rank_thresholds`: this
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
    let (outcome, _, no_opinion, unsure) = classify_llm_outcome(
        Err(anyhow::anyhow!("connection refused")),
        below_min_plausible,
        &RankerBands::default(),
    );
    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
    assert_eq!(trigger, Some(ConfirmTrigger::NoOpinion));
    let ResolutionVerdict::Ambiguous { pick, alternatives } = verdict else {
        panic!("the no-opinion path must be Ambiguous");
    };
    offered_shortlist(&pick, &alternatives)
}

// spec: content-resolution/ollama-unreachable-with-a-plausible-candidate-asks-instead-of-playing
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
        .map(|i| {
            candidate(
                &format!("b00000{i}"),
                &format!("Show {i}"),
                0.9 - 0.01 * i as f32,
            )
        })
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
    let (outcome, _, no_opinion, unsure) =
        classify_llm_outcome(picked(0), false, &RankerBands::default());
    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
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
        .map(|c| Candidate {
            phonetic: true,
            ..c
        })
        .collect();

    for set in [plain.to_vec(), flagged] {
        let subset: Vec<&Candidate> = set.iter().collect();
        let cases: Vec<(anyhow::Result<RankResult>, bool, Option<usize>)> = vec![
            (picked(1), false, Some(1)),
            (Ok(RankResult::NoMatch { confidence: None }), false, None),
            (Ok(RankResult::Invalid), false, None),
            (Err(anyhow::anyhow!("connection refused")), false, Some(0)),
            (Err(anyhow::anyhow!("timeout")), true, None),
        ];
        for (ranked, below_min_plausible, expected_index) in cases {
            let (outcome, path, no_opinion, unsure) =
                classify_llm_outcome(ranked, below_min_plausible, &RankerBands::default());
            let played = verdict_for_outcome(&outcome, &subset, no_opinion, unsure)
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

// ── the same outcomes with a Kev probability (kev-ranker, task 5.6) ───────
//
// The tests above pass `confidence: None`, which is what Gemma returns. Kev
// always reports its top probability; these are the same outcomes with one.

fn kev_picked(index: usize, p: f32) -> anyhow::Result<RankResult> {
    Ok(RankResult::Picked {
        index,
        reason: None,
        confidence: Some(p),
    })
}

#[test]
fn every_classified_kev_outcome_maps_to_its_play_or_refuse() {
    // `every_classified_llm_outcome_maps_to_todays_play_or_refuse` with Kev's
    // probabilities: a play-band pick plays the subset candidate it names, and
    // `none` refuses however sure Kev is of it.
    let a = candidate("m001n1q3", "PM", 0.8);
    let b = candidate("b000yyyy", "PM News", 0.7);
    let subset = vec![&a, &b];

    let cases: Vec<(anyhow::Result<RankResult>, bool, &str, Option<&Candidate>)> = vec![
        (kev_picked(1, 0.8552), false, "llm_ranked", Some(&b)),
        (kev_picked(0, 0.6), true, "llm_ranked", Some(&a)),
        (
            Ok(RankResult::NoMatch {
                confidence: Some(0.789),
            }),
            false,
            "llm_none",
            None,
        ),
        (
            Ok(RankResult::NoMatch {
                confidence: Some(0.2),
            }),
            false,
            "llm_none",
            None,
        ),
        (Ok(RankResult::Invalid), false, "llm_invalid", None),
        (
            Err(anyhow::anyhow!("POST http://kev/v1/systemone")),
            false,
            "fallback_no_opinion",
            Some(&a),
        ),
        (
            Err(anyhow::anyhow!("POST http://kev/v1/systemone")),
            true,
            "fallback_low_confidence",
            None,
        ),
    ];

    for (ranked, below_min_plausible, expected_path, expected_play) in cases {
        let (outcome, path, no_opinion, unsure) =
            classify_llm_outcome(ranked, below_min_plausible, &RankerBands::default());
        assert_eq!(path, expected_path);
        let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
        if expected_path == "llm_ranked" {
            assert_eq!(trigger, None, "a play-band pick plays unconfirmed");
        }
        assert_eq!(
            verdict.into_pick().as_ref(),
            expected_play,
            "rank_path={expected_path}"
        );
    }
}

#[test]
fn a_phonetic_kev_play_band_pick_is_still_ambiguous() {
    // `a_phonetic_pick_is_ambiguous_even_when_the_llm_chose_it` with a Kev
    // play-band probability: the band does not override the sound-alike rule.
    let a = candidate("b006qk11", "Less Ordinary", 0.5);
    let b = phonetic_candidate("p02nrss1", "More or Less", 0.5);
    let subset = vec![&a, &b];

    let (outcome, rank_path, no_opinion, unsure) =
        classify_llm_outcome(kev_picked(1, 0.95), false, &RankerBands::default());
    assert_eq!(rank_path, "llm_ranked");
    assert!(!no_opinion);
    assert!(!unsure);

    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
    assert_eq!(trigger, Some(ConfirmTrigger::Phonetic));
    assert_eq!(
        verdict,
        ResolutionVerdict::Ambiguous {
            pick: b.clone(),
            alternatives: vec![a.clone()],
        }
    );
}
