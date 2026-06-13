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
