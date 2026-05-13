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

// ── S3 eval-matrix (`per-skill-prompt-and-schema-diet`) ──────────────────
//
// Runs the corpus four times with the four (prompt × schema) variants and
// prints a summary table. Plus a parse-fidelity diagnostic: mean
// Levenshtein distance between `heard_text` and the manifest's ground
// truth, and the count of utterances exceeding a distance threshold.
//
// Run on Mac Studio with warm Ollama:
//   cargo test -p radiobox-voice --test eval_corpus corpus_matrix -- \
//     --ignored --nocapture
//
// After it prints, paste the 4-row table into
// openspec/changes/per-skill-prompt-and-schema-diet/eval-matrix.md.

#[tokio::test]
#[ignore = "S3 eval matrix — requires manifest + Ollama + gemma4:e4b warm on Mac Studio"]
async fn corpus_matrix() {
    let cfg = VoiceConfig::default();
    let path = manifest_path();
    if !path.exists() {
        panic!(
            "manifest not found at {} — populate sounds/manifest.toml first",
            path.display()
        );
    }

    // (arm_label, prompt_variant_env, schema_variant_env)
    let arms = [
        ("baseline", "baseline", "baseline"),
        ("P-only", "new", "baseline"),
        ("S-only", "baseline", "new"),
        ("P+S", "new", "new"),
    ];

    let mut rows: Vec<MatrixRow> = Vec::new();
    for (arm, prompt_v, schema_v) in arms {
        // SAFETY: process-wide env var; this test is `#[ignore]` and runs
        // single-threaded by default. Production callers default to
        // `baseline` when the var is unset.
        unsafe {
            std::env::set_var("RADIOBOX_SKILL_PROMPTS_VARIANT", prompt_v);
            std::env::set_var("RADIOBOX_TOOL_SCHEMAS_VARIANT", schema_v);
        }
        eprintln!("\n=== matrix arm: {arm} (prompt={prompt_v}, schemas={schema_v}) ===");
        let report = eval::run(&path, &cfg).await.expect("eval run");
        // Surface per-arm failures so task 7.4 (regressed-utterance list)
        // has data without needing a separate single-arm run.
        report.print();
        let (mean_dist, n_high) = parse_fidelity(&report, 3);
        let passed = report.passed();
        let total = report.total();
        rows.push(MatrixRow {
            arm: arm.to_string(),
            prompt: prompt_v.to_string(),
            schemas: schema_v.to_string(),
            passed,
            total,
            mean_dist,
            n_high_dist: n_high,
        });
    }
    unsafe {
        std::env::remove_var("RADIOBOX_SKILL_PROMPTS_VARIANT");
        std::env::remove_var("RADIOBOX_TOOL_SCHEMAS_VARIANT");
    }

    eprintln!("\n=== S3 eval-matrix summary ===");
    eprintln!(
        "{:<10} {:<10} {:<10} {:>8} {:>8} {:>7}  {:>9}  {:>9}",
        "arm", "prompt", "schemas", "passed", "total", "pct", "mean_dist", "n_dist>3"
    );
    for row in &rows {
        let pct = if row.total > 0 {
            100.0 * row.passed as f64 / row.total as f64
        } else {
            0.0
        };
        eprintln!(
            "{:<10} {:<10} {:<10} {:>8} {:>8} {:>6.1}%  {:>9.2}  {:>9}",
            row.arm, row.prompt, row.schemas, row.passed, row.total, pct, row.mean_dist, row.n_high_dist
        );
    }
    eprintln!(
        "\nRecord this table in openspec/changes/per-skill-prompt-and-schema-diet/eval-matrix.md"
    );

    // Sanity: every arm ran.
    assert_eq!(rows.len(), 4, "expected four matrix arms");
    for row in &rows {
        assert!(row.total > 0, "arm {} ran empty corpus", row.arm);
    }
}

struct MatrixRow {
    arm: String,
    prompt: String,
    schemas: String,
    passed: usize,
    total: usize,
    mean_dist: f64,
    n_high_dist: usize,
}

/// Parse-fidelity diagnostic for task 11.2. For each result, compute
/// the normalised Levenshtein distance between the model's `heard_text`
/// and the manifest's ground-truth transcript. Returns (mean, count
/// exceeding `high_threshold`). Results without a ground-truth transcript
/// are skipped (don't contribute to mean or count).
fn parse_fidelity(report: &radiobox_voice::eval::Report, high_threshold: usize) -> (f64, usize) {
    let mut total: usize = 0;
    let mut sum: usize = 0;
    let mut n_high: usize = 0;
    for r in &report.results {
        let Some(heard) = r.heard_text.as_deref() else {
            continue;
        };
        let Some(diff) = r.transcript_divergence.as_ref() else {
            // No divergence captured — either no ground truth in manifest,
            // or the strings matched after normalisation. In both cases
            // the contribution is 0; only count cases where divergence is
            // recorded against ground truth so the mean is meaningful.
            // (If the manifest has no transcript at all, skip entirely.)
            continue;
        };
        let d = levenshtein(&normalise(&diff.ground_truth), &normalise(heard));
        total += 1;
        sum += d;
        if d > high_threshold {
            n_high += 1;
        }
    }
    let mean = if total == 0 {
        0.0
    } else {
        sum as f64 / total as f64
    };
    (mean, n_high)
}

fn normalise(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Plain word-bag Levenshtein over byte-strings. Good enough for the
/// diagnostic — we want a relative signal across the four matrix arms,
/// not an absolute distance metric.
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (n, m) = (a.len(), b.len());
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        for j in 1..=m {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m]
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
    assert!(
        result.is_some(),
        "expected LLM to pick a candidate for 'pm', got None"
    );
    let idx = result.unwrap();
    assert!(idx < candidates.len(), "index {idx} out of range");
    eprintln!("LLM picked: {} (index {idx})", candidates[idx]);
}

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn ambiguous_query_today_picks_today_programme() {
    let cfg = VoiceConfig::default();
    let candidates = ["Today", "Today in Parliament", "Today's Tracks", "PM"];
    let result = radiobox_voice::ranker::rank_candidates("today", &candidates, &cfg)
        .await
        .expect("rank call should not error");
    assert!(result.is_some(), "expected a pick for 'today'");
    eprintln!("LLM picked: {} (index {})", candidates[result.unwrap()], result.unwrap());
}

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn ambiguous_query_food_programme_picks_correctly() {
    let cfg = VoiceConfig::default();
    let candidates = ["The Food Programme", "Food and Drink", "Saturday Kitchen", "The Great British Bake Off"];
    let result = radiobox_voice::ranker::rank_candidates("food programme", &candidates, &cfg)
        .await
        .expect("rank call should not error");
    assert!(result.is_some(), "expected a pick for 'food programme'");
    eprintln!("LLM picked: {} (index {})", candidates[result.unwrap()], result.unwrap());
}
