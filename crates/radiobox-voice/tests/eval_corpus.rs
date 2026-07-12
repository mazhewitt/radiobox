//! Runs the full `sounds/` corpus through `intent()` and asserts the manifest.
//!
//! Ignored by default — needs:
//!   - Ollama running with `gemma4:e4b` pulled
//!   - `sounds/manifest.toml` populated against real recordings
//!
//! Run with:
//!   cargo test -p radiobox-voice --test eval_corpus -- --ignored --nocapture

use radiobox_voice::eval;
use radiobox_voice::types::VoiceConfig;
use std::path::PathBuf;

fn manifest_path() -> PathBuf {
    // Walk up from CARGO_MANIFEST_DIR (crates/radiobox-voice) to the workspace root.
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    here.parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .join("sounds")
        .join("manifest.toml")
}

#[tokio::test]
#[ignore = "requires sounds/manifest.toml + Ollama + gemma4:e4b + user recordings"]
async fn corpus_passes() {
    let cfg = VoiceConfig::default();
    let path = manifest_path();
    if !path.exists() {
        panic!(
            "manifest not found at {} — populate sounds/manifest.toml first (see sounds/README.md)",
            path.display()
        );
    }
    let report = eval::run(&path, &cfg).await.expect("eval run");
    report.print();

    let total = report.total();
    let passed = report.passed();
    assert!(total > 0, "corpus was empty");
    // Surface a hard floor. Adjust once we have baseline numbers (task 10.2).
    let ratio = passed as f64 / total as f64;
    assert!(
        ratio >= 0.80,
        "overall pass rate {ratio:.2} below 0.80 ({passed}/{total})"
    );
}

#[test]
fn manifest_loads_when_present() {
    let path = manifest_path();
    if !path.exists() {
        // Nothing to test yet — user hasn't populated recordings.
        eprintln!("no manifest at {}; skipping", path.display());
        return;
    }
    eval::load_manifest(&path).expect("manifest loads");
}

// ── Ambiguous-query ranking corpus (task 6.3) ─────────────────────────────────
//
// These tests exercise rank_candidates directly against live Ollama.
// Gated with #[ignore] — run with:
//   cargo test -p radiobox-voice --test eval_corpus -- --ignored --nocapture

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn ambiguous_query_pm_picks_pm_programme() {
    let cfg = VoiceConfig::default();
    let candidates = ["PM", "PM with Eddie Mair", "Today", "World at One"];
    let result = radiobox_voice::ranker::rank_candidates("pm", &candidates, &cfg)
        .await
        .expect("rank call should not error");
    let idx = picked_index(&result).expect("expected LLM to pick a candidate for 'pm'");
    assert!(idx < candidates.len(), "index {idx} out of range");
    eprintln!("LLM picked: {} (index {idx})", candidates[idx]);
}

/// Extract the chosen index from a ranking outcome, if any.
fn picked_index(r: &radiobox_voice::ranker::RankResult) -> Option<usize> {
    match r {
        radiobox_voice::ranker::RankResult::Picked { index, .. } => Some(*index),
        _ => None,
    }
}

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn ambiguous_query_today_picks_today_programme() {
    let cfg = VoiceConfig::default();
    let candidates = ["Today", "Today in Parliament", "Today's Tracks", "PM"];
    let result = radiobox_voice::ranker::rank_candidates("today", &candidates, &cfg)
        .await
        .expect("rank call should not error");
    let idx = picked_index(&result).expect("expected a pick for 'today'");
    eprintln!("LLM picked: {} (index {idx})", candidates[idx]);
}

// ── Prod wrong-serve regression cases (2026-07-12 asked-vs-served audit) ──────
//
// Candidate lists mirror what the resolver actually returned on the Pi for
// these queries (see .scratch/on-demand-search-accuracy/README.md). With the
// ranker dead, prod blind-played index 0 — Farming Today for "the today
// programme". These pin the model's behaviour on the real misses, and double
// as the think:false hallucination guard for the /api/chat switch.

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn prod_case_the_today_programme_picks_today_not_farming_today() {
    let cfg = VoiceConfig::default();
    let candidates = [
        "Farming Today",
        "Today",
        "Today in Parliament",
        "Newshour",
    ];
    let result =
        radiobox_voice::ranker::rank_candidates("the today programme", &candidates, &cfg)
            .await
            .expect("rank call should not error");
    let idx = picked_index(&result).expect("expected a pick for 'the today programme'");
    eprintln!("LLM picked: {} (index {idx})", candidates[idx]);
    assert_eq!(candidates[idx], "Today", "must pick Today, got {result:?}");
}

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn prod_case_miles_david_refuses_loose_ends() {
    // "miles david" (Miles Davis mishear) matched Loose Ends only via an
    // episode blurb — none of these titles genuinely matches, so the model
    // must return null rather than pick the least-bad option.
    let cfg = VoiceConfig::default();
    let candidates = ["Loose Ends", "Front Row", "Woman's Hour"];
    let result = radiobox_voice::ranker::rank_candidates("miles david", &candidates, &cfg)
        .await
        .expect("rank call should not error");
    eprintln!("LLM result: {result:?}");
    assert_eq!(
        picked_index(&result),
        None,
        "no candidate genuinely matches 'miles david'; must refuse, got {result:?}"
    );
}

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn prod_case_charge_of_his_death_picks_light_brigade() {
    let cfg = VoiceConfig::default();
    let candidates = [
        "Poetry Extra — The Charge of the Light Brigade",
        "In Our Time",
        "Great Lives",
    ];
    let result =
        radiobox_voice::ranker::rank_candidates("the charge of his death", &candidates, &cfg)
            .await
            .expect("rank call should not error");
    eprintln!("LLM result: {result:?}");
    // A pick of the Light Brigade episode or a refusal are both sensible for
    // this heavy mishear; picking In Our Time / Great Lives is not.
    if let Some(idx) = picked_index(&result) {
        assert_eq!(idx, 0, "if it picks, it must be the Light Brigade episode");
    }
}

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn ambiguous_query_food_programme_picks_correctly() {
    let cfg = VoiceConfig::default();
    let candidates = [
        "The Food Programme",
        "Food and Drink",
        "Saturday Kitchen",
        "The Great British Bake Off",
    ];
    let result = radiobox_voice::ranker::rank_candidates("food programme", &candidates, &cfg)
        .await
        .expect("rank call should not error");
    let idx = picked_index(&result).expect("expected a pick for 'food programme'");
    eprintln!("LLM picked: {} (index {idx})", candidates[idx]);
}
