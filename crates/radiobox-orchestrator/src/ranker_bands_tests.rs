//! Tests for `ranker_bands.rs` and for the banded `classify_llm_outcome` /
//! `verdict_for_outcome` (openspec change `kev-ranker`, tasks 4.1 to 4.3).

use super::*;
use crate::on_demand::{classify_llm_outcome, verdict_for_outcome, LlmOutcome};
use crate::ranking::{Candidate, ConfirmTrigger, ResolutionVerdict};
use radiobox_voice::ranker::RankResult;
use std::collections::HashMap;

fn kev_pick(index: usize, p: f32) -> anyhow::Result<RankResult> {
    Ok(RankResult::Picked {
        index,
        reason: None,
        confidence: Some(p),
    })
}

fn kev_none(p: f32) -> anyhow::Result<RankResult> {
    Ok(RankResult::NoMatch {
        confidence: Some(p),
    })
}

fn classify(
    ranked: anyhow::Result<RankResult>,
    below: bool,
) -> (LlmOutcome, &'static str, bool, bool) {
    classify_llm_outcome(ranked, below, &RankerBands::default())
}

// ── task 4.1: the bands in classify_llm_outcome ──────────────────────────

// spec: content-resolution/a-confident-ranker-pick-plays
#[test]
fn a_pick_at_play_at_plays() {
    assert_eq!(
        classify(kev_pick(1, 0.6), false),
        (LlmOutcome::Play(1), "llm_ranked", false, false)
    );
    assert_eq!(
        classify(kev_pick(1, 0.95), false),
        (LlmOutcome::Play(1), "llm_ranked", false, false)
    );
}

// spec: content-resolution/an-unsure-ranker-pick-asks-which-programme-was-meant
#[test]
fn a_mid_band_pick_plays_flagged_unsure() {
    for p in [0.59, 0.4] {
        assert_eq!(
            classify(kev_pick(2, p), false),
            (LlmOutcome::Play(2), "llm_ranked", false, true),
            "p = {p}"
        );
    }
}

// spec: content-resolution/a-weak-ranker-pick-is-refused-without-asking
#[test]
fn a_weak_pick_refuses_as_llm_none() {
    assert_eq!(
        classify(kev_pick(0, 0.39), false),
        (LlmOutcome::Refuse, "llm_none", false, false)
    );
}

// spec: content-resolution/the-ranker-finds-no-confident-match
// spec: content-resolution/a-weak-none-is-still-a-refusal
#[test]
fn none_refuses_at_any_probability() {
    for p in [0.1, 0.9] {
        assert_eq!(
            classify(kev_none(p), false),
            (LlmOutcome::Refuse, "llm_none", false, false),
            "p = {p}"
        );
    }
}

#[test]
fn ranker_errors_keep_todays_fallbacks() {
    assert_eq!(
        classify(Err(anyhow::anyhow!("connection refused")), false),
        (LlmOutcome::Play(0), "fallback_no_opinion", true, false)
    );
    assert_eq!(
        classify(Err(anyhow::anyhow!("timeout")), true),
        (LlmOutcome::Refuse, "fallback_low_confidence", false, false)
    );
}

#[test]
fn a_pick_without_a_probability_plays_as_today() {
    // The Gemma ranker reports no p: a pick plays at any score, never unsure.
    let gemma = Ok(RankResult::Picked {
        index: 1,
        reason: Some("ok".into()),
        confidence: None,
    });
    let strict = RankerBands {
        play_at: 1.0,
        ask_at: 1.0,
    };
    assert_eq!(
        classify_llm_outcome(gemma, false, &strict),
        (LlmOutcome::Play(1), "llm_ranked", false, false)
    );
}

#[test]
fn the_thresholds_come_from_the_bands_not_constants() {
    let bands = RankerBands {
        play_at: 0.8,
        ask_at: 0.5,
    };
    assert_eq!(bands.band(0.7), Band::Ask);
    assert_eq!(bands.band(0.45), Band::Refuse);
    assert_eq!(bands.band(0.8), Band::Play);
}

// ── task 4.2: the unsure trigger in verdict_for_outcome ──────────────────

fn candidate(id: &str, title: &str, phonetic: bool) -> Candidate {
    Candidate {
        programme_id: id.to_string(),
        title: title.to_string(),
        href: format!("/sounds/play/{id}"),
        source: None,
        score: Some(0.7),
        phonetic,
    }
}

#[test]
fn a_mid_band_pick_is_ambiguous_with_trigger_unsure() {
    let a = candidate("m001n1q3", "PM", false);
    let b = candidate("b000yyyy", "PM News", false);
    let subset = vec![&a, &b];
    let (outcome, path, no_opinion, unsure) = classify(kev_pick(1, 0.5), false);
    let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);
    assert_eq!(path, "llm_ranked");
    assert_eq!(trigger, Some(ConfirmTrigger::Unsure));
    assert_eq!(
        verdict,
        ResolutionVerdict::Ambiguous {
            pick: b.clone(),
            alternatives: vec![a.clone()],
        }
    );
    // The same pick above play_at is confident.
    let (outcome, _, no_opinion, unsure) = classify(kev_pick(1, 0.7), false);
    assert_eq!(
        verdict_for_outcome(&outcome, &subset, no_opinion, unsure),
        (ResolutionVerdict::Confident(b), None)
    );
}

#[test]
fn trigger_precedence_is_no_opinion_then_phonetic_then_unsure() {
    let plain = candidate("m001n1q3", "PM", false);
    let phon = candidate("p02nrss1", "More or Less", true);
    let play = LlmOutcome::Play(0);
    let t =
        |c: &Candidate, no_opinion, unsure| verdict_for_outcome(&play, &[c], no_opinion, unsure).1;

    assert_eq!(t(&phon, true, true), Some(ConfirmTrigger::NoOpinion));
    assert_eq!(t(&plain, true, true), Some(ConfirmTrigger::NoOpinion));
    assert_eq!(t(&phon, false, true), Some(ConfirmTrigger::Phonetic));
    assert_eq!(t(&plain, false, true), Some(ConfirmTrigger::Unsure));
    assert_eq!(t(&plain, false, false), None);
}

#[test]
fn unsure_logs_as_unsure() {
    assert_eq!(ConfirmTrigger::Unsure.as_str(), "unsure");
}

// ── from_lookup (task 4.4; the settings are wired in section 5) ──────────

fn lookup(pairs: &[(&str, &str)]) -> RankerBands {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    RankerBands::from_lookup(&move |k: &str| map.get(k).cloned())
}

#[test]
fn from_lookup_defaults_to_point_six_and_point_four() {
    assert_eq!(
        lookup(&[]),
        RankerBands {
            play_at: 0.6,
            ask_at: 0.4
        }
    );
}

#[test]
fn from_lookup_reads_both_settings() {
    assert_eq!(
        lookup(&[
            ("RADIOBOX_KEV_PLAY_AT", "0.7"),
            ("RADIOBOX_KEV_ASK_AT", "0.3")
        ]),
        RankerBands {
            play_at: 0.7,
            ask_at: 0.3
        }
    );
    // One setting alone overrides only itself.
    assert_eq!(
        lookup(&[("RADIOBOX_KEV_PLAY_AT", "0.5")]),
        RankerBands {
            play_at: 0.5,
            ask_at: 0.4
        }
    );
}

#[test]
fn from_lookup_falls_back_to_both_defaults_on_a_bad_value() {
    for pairs in [
        vec![("RADIOBOX_KEV_PLAY_AT", "1.5")],
        vec![("RADIOBOX_KEV_ASK_AT", "-0.1")],
        vec![
            ("RADIOBOX_KEV_PLAY_AT", "0.3"),
            ("RADIOBOX_KEV_ASK_AT", "0.5"),
        ],
        vec![
            ("RADIOBOX_KEV_PLAY_AT", "high"),
            ("RADIOBOX_KEV_ASK_AT", "0.2"),
        ],
        vec![("RADIOBOX_KEV_PLAY_AT", "NaN")],
    ] {
        assert_eq!(lookup(&pairs), RankerBands::default(), "{pairs:?}");
    }
}

// ── task 4.3: the 88 recorded Kev answers through the bands ──────────────

#[derive(Debug, Default, PartialEq)]
struct Counts {
    correct_plays: usize,
    wrong_plays: usize,
    asks: usize,
    asks_top_right: usize,
    correct_refusals: usize,
    false_refusals: usize,
    weak_title_refusals: usize,
}

/// Every recorded reply, parsed by the real Kev client and classified with the
/// default bands. Counts per design D3 / tasks.md 2.2. A threshold change that
/// moves these counts must update them on purpose.
#[test]
fn the_fixture_rows_fall_into_the_recorded_bands_at_point_six_point_four() {
    use radiobox_voice::kev::{build_request, parse_reply};
    use serde_json::Value;

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../radiobox-voice/tests/fixtures/kev-ranker");
    let mut counts = Counts::default();
    let mut rows = 0;
    for entry in std::fs::read_dir(&dir).expect("Kev fixture directory") {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !(name.starts_with("case") && name.ends_with(".json")) {
            continue;
        }
        rows += 1;
        let row: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let titles: Vec<&str> = row["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap())
            .collect();
        let accept: Vec<&str> = row["accept"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap())
            .collect();
        let req = build_request(row["query"].as_str().unwrap(), &titles);
        let ranked = parse_reply(&req, &serde_json::to_vec(&row["response"]).unwrap());
        let chose_a_title = matches!(ranked, RankResult::Picked { .. });

        let (outcome, path, _, unsure) =
            classify_llm_outcome(Ok(ranked), false, &RankerBands::default());
        match outcome {
            LlmOutcome::Play(i) => {
                let right = accept.contains(&titles[i]);
                if unsure {
                    counts.asks += 1;
                    counts.asks_top_right += usize::from(right);
                } else if right {
                    counts.correct_plays += 1;
                } else {
                    counts.wrong_plays += 1;
                }
            }
            LlmOutcome::Refuse => {
                assert_eq!(path, "llm_none", "{name}");
                if chose_a_title {
                    counts.weak_title_refusals += 1;
                } else if accept.contains(&"none") {
                    counts.correct_refusals += 1;
                } else {
                    counts.false_refusals += 1;
                }
            }
        }
    }
    assert_eq!(rows, 88);
    assert_eq!(
        counts,
        Counts {
            correct_plays: 54,
            wrong_plays: 0,
            asks: 6,
            asks_top_right: 4,
            correct_refusals: 26,
            false_refusals: 2,
            weak_title_refusals: 0,
        }
    );
}
