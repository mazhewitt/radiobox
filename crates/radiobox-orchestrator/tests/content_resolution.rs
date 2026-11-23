//! content-resolution: the orchestrator half of the canonical-score contract.
//!
//! The resolver scores "pm" against "PM" at 1.0 and short-circuits on it
//! (resolver/tests/unit/mergedSearch.test.ts, resolver/tests/resolve.test.ts);
//! these tests prove the orchestrator then takes that candidate on the
//! deterministic-clear path under the shipped thresholds.

use radiobox_orchestrator::ranking::{select, Candidate, RankDecision, Thresholds};

fn pm(score: f32) -> Candidate {
    Candidate {
        programme_id: "b006qskw".to_string(),
        title: "PM".to_string(),
        href: "/sounds/brand/b006qskw".to_string(),
        source: Some("tier1".to_string()),
        score: Some(score),
        phonetic: false,
    }
}

// spec: content-resolution/single-token-exact-match-keeps-working
#[test]
fn single_token_exact_match_scored_one_is_deterministic_clear_under_shipped_thresholds() {
    let decision = select(&[pm(1.0)], &Thresholds::default());

    assert_eq!(decision, RankDecision::DeterministicClear(0));
}
