//! Unit tests for `ranker_backend`. The HTTP-level behaviour (no Gemma call on
//! the Kev backend, the rank events, the answer turn) is in
//! `tests/content_resolution_kev_ranker.rs`.

use super::*;

fn candidate(id: &str, title: &str) -> Candidate {
    Candidate {
        programme_id: id.to_string(),
        title: title.to_string(),
        href: format!("/sounds/play/{id}"),
        source: None,
        score: Some(0.7),
        phonetic: false,
    }
}

fn kev() -> RankerBackend {
    RankerBackend::Kev(KevSettings {
        url: "http://127.0.0.1:1".to_string(),
        timeout: Duration::from_millis(50),
        bands: RankerBands::default(),
        temperature: DEFAULT_KEV_TEMPERATURE,
    })
}

fn llm_needed() -> RankDecision {
    RankDecision::LlmNeeded {
        indices: vec![0, 1],
        below_min_plausible: false,
    }
}

fn shortlist() -> Vec<Candidate> {
    vec![candidate("a", "Alpha"), candidate("b", "Beta")]
}

#[tokio::test]
async fn an_answered_id_in_the_shortlist_is_the_pick() {
    let pick = with_answered_candidate(Some("b".to_string()), async {
        answered_pick(&kev(), &shortlist(), &llm_needed(), "beta")
    })
    .await;
    assert_eq!(pick.map(|c| c.programme_id), Some("b".to_string()));
}

#[tokio::test]
async fn an_answered_id_missing_from_the_shortlist_is_ranked() {
    let pick = with_answered_candidate(Some("z".to_string()), async {
        answered_pick(&kev(), &shortlist(), &llm_needed(), "beta")
    })
    .await;
    assert_eq!(pick, None);
}

/// Not an answer turn: no scope at all, or a scope with no id.
#[tokio::test]
async fn a_turn_that_answered_nothing_is_ranked() {
    assert_eq!(
        answered_pick(&kev(), &shortlist(), &llm_needed(), "beta"),
        None
    );
    let pick = with_answered_candidate(None, async {
        answered_pick(&kev(), &shortlist(), &llm_needed(), "beta")
    })
    .await;
    assert_eq!(pick, None);
}

/// The deterministic fast path keeps its own pick and log line, and the Gemma
/// backend keeps today's semantics (the rollback promise).
#[tokio::test]
async fn only_a_kev_ranker_call_is_skipped() {
    let pick = with_answered_candidate(Some("b".to_string()), async {
        (
            answered_pick(
                &kev(),
                &shortlist(),
                &RankDecision::DeterministicClear(0),
                "beta",
            ),
            answered_pick(&RankerBackend::Gemma, &shortlist(), &llm_needed(), "beta"),
        )
    })
    .await;
    assert_eq!(pick, (None, None));
}

/// A Kev transport failure is `Err` with no answer for the log line, and no
/// other ranker is tried (design D6).
#[tokio::test]
async fn an_unreachable_kev_is_an_error_with_no_answer() {
    let call = rank(&kev(), "pm", &["PM", "PM News"]).await;
    assert!(call.ranked.is_err());
    assert!(call.kev.expect("Kev backend").answer.is_none());
    assert_eq!(call.bands, RankerBands::default());
}
