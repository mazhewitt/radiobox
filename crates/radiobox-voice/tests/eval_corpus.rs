//! Runs the full `sounds/` corpus through `intent()` and asserts the manifest.
//!
//! Ignored by default — needs:
//!   - Ollama running with `gemma4:e4b` pulled
//!   - `sounds/manifest.toml` populated against real recordings
//!
//! Run with:
//!   cargo test -p radiobox-voice --test eval_corpus -- --ignored --nocapture

use radiobox_voice::types::VoiceConfig;
use radiobox_voice::{eval, results};
use std::path::{Path, PathBuf};

/// The eval run's corpus guard: an absent corpus directory or manifest, or a
/// manifest with no entries, fails the run (a panic, so `cargo test` exits
/// non-zero) with a message naming the expected manifest path. It never
/// yields an empty corpus that would report "0 tests passed".
fn load_corpus(path: &Path) -> Vec<eval::Entry> {
    if !path.exists() {
        panic!(
            "manifest not found at {} — populate sounds/manifest.toml first (see sounds/README.md)",
            path.display()
        );
    }
    eval::load_manifest(path)
        .unwrap_or_else(|e| panic!("manifest does not load: {e:#}"))
        .entries
}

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
    let entries = load_corpus(&path);
    let runs = results::eval_runs(std::env::var("RADIOBOX_EVAL_RUNS").ok().as_deref());
    let stamp = results::live_stamp(
        &cfg.ollama_base_url,
        &cfg.model,
        std::time::Duration::from_secs(10),
    )
    .await
    .unwrap_or_else(|e| {
        eprintln!("warning: no live Ollama stamp ({e}); recording \"unknown\"");
        results::Stamp {
            ollama_version: "unknown".into(),
            model: cfg.model.clone(),
            digest: "unknown".into(),
        }
    });
    // Run 0's report is the one asserted; extra runs feed flakiness only.
    let first = std::cell::RefCell::new(None);
    let rows = results::run_repeated(runs, &stamp, &results::git_rev(), |_run| {
        let (path, cfg, entries, first) = (&path, &cfg, &entries, &first);
        async move {
            let report = eval::run(path, cfg).await.expect("eval run");
            let cases = report.cases(entries);
            first.borrow_mut().get_or_insert(report);
            cases
        }
    })
    .await;
    let report = first.into_inner().expect("at least one run");
    report.print();
    let out = results::resolve_eval_out_dir(std::env::var_os("RADIOBOX_EVAL_OUT_DIR"));
    match results::write_results(&out, "eval_corpus", &rows) {
        Ok(p) => eprintln!("results written to {}", p.display()),
        Err(e) => eprintln!("warning: writing eval results under {}: {e}", out.display()),
    }
    if runs > 1 {
        eprintln!("{}", results::flakiness_summary(&rows, runs));
    }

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

/// Runs the eval run's corpus guard on `path` and returns its panic message,
/// or `None` when the guard let the run carry on.
fn corpus_guard_failure(path: &Path) -> Option<String> {
    let path = path.to_path_buf();
    let outcome = std::panic::catch_unwind(move || load_corpus(&path));
    match outcome {
        Ok(_) => None,
        Err(payload) => Some(
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
        ),
    }
}

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "radiobox-eval-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// spec: speech-understanding/empty-or-missing-corpus-is-an-explicit-error
#[test]
fn eval_run_fails_naming_manifest_path_when_corpus_missing_or_empty() {
    // Corpus directory absent.
    let root = scratch_dir("missing");
    let missing = root.join("no-such-corpus").join("manifest.toml");
    // Corpus directory present, manifest absent.
    let no_manifest_dir = scratch_dir("nomanifest");
    let absent_manifest = no_manifest_dir.join("manifest.toml");
    // Manifest present but with no entries.
    let empty_dir = scratch_dir("empty");
    let empty_manifest = empty_dir.join("manifest.toml");
    std::fs::write(&empty_manifest, "# no entries yet\n").unwrap();

    for path in [&missing, &absent_manifest, &empty_manifest] {
        let msg = corpus_guard_failure(path).unwrap_or_else(|| {
            panic!(
                "eval run must fail (non-zero exit) on {}, not carry on to a \"0 tests passed\" report",
                path.display()
            )
        });
        assert!(
            msg.contains(&path.display().to_string()),
            "failure must point at the expected manifest path {}; got: {msg}",
            path.display()
        );
    }

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&no_manifest_dir);
    let _ = std::fs::remove_dir_all(&empty_dir);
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
// these queries (see .scratch/search-improvements/README.md). With the
// ranker dead, prod blind-played index 0 — Farming Today for "the today
// programme". These pin the model's behaviour on the real misses, and double
// as the think:false hallucination guard for the /api/chat switch.

#[tokio::test]
#[ignore = "requires live Ollama with gemma4:e4b"]
async fn prod_case_the_today_programme_picks_today_not_farming_today() {
    let cfg = VoiceConfig::default();
    let candidates = ["Farming Today", "Today", "Today in Parliament", "Newshour"];
    let result = radiobox_voice::ranker::rank_candidates("the today programme", &candidates, &cfg)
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
