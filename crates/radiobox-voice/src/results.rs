//! Durable eval results shared by the `eval_corpus` and `corpus_replay`
//! harnesses: the live Ollama stamp, one JSONL row per case under
//! `target/evals/<harness>/<timestamp>.jsonl`, the `RADIOBOX_EVAL_RUNS`
//! repeat loop, and the per-row flakiness count. Compare two runs with
//! `scripts/eval-compare.py a.jsonl b.jsonl`.

use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment a run happened under. A difference in either field is an
/// environment change (see `tests/corpus_replay.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Stamp {
    pub ollama_version: String,
    pub model: String,
    pub digest: String,
}

pub fn parse_version(body: &str) -> Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("/api/version: {e}"))?;
    v["version"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("/api/version: no version in {body}"))
}

pub fn parse_digest(body: &str, model: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|e| format!("/api/tags: {e}"))?;
    v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["name"].as_str() == Some(model) || m["model"].as_str() == Some(model))
        .and_then(|m| m["digest"].as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("/api/tags: model {model} not present"))
}

/// Live stamp from Ollama. Both GETs share a bounded client so a wedged
/// Ollama fails the leg instead of hanging `test-all`.
pub async fn live_stamp(base_url: &str, model: &str, timeout: Duration) -> Result<Stamp, String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())?;
    let base = base_url.trim_end_matches('/');
    let get = |path: &'static str| {
        let req = client.get(format!("{base}{path}"));
        async move {
            req.send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| format!("GET {path}: {e}"))?
                .text()
                .await
                .map_err(|e| format!("GET {path}: {e}"))
        }
    };
    let ollama_version = parse_version(&get("/api/version").await?)?;
    let digest = parse_digest(&get("/api/tags").await?, model)?;
    Ok(Stamp {
        ollama_version,
        model: model.to_string(),
        digest,
    })
}

pub fn git_rev() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// One evaluated case, as a harness produces it. `case` is the row's
/// position in the corpus: inputs repeat (the replay corpus has ten
/// "Stop." rows), so rows are identified by position, not text.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    pub case: usize,
    pub input: String,
    pub expected: String,
    pub actual: String,
    pub pass: bool,
    pub latency_ms: u128,
}

/// One JSONL line: the case plus the environment and run index.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ResultRow {
    pub case: usize,
    pub input: String,
    pub expected: String,
    pub actual: String,
    pub pass: bool,
    pub latency_ms: u128,
    pub model: String,
    pub digest: String,
    pub ollama_version: String,
    pub git_rev: String,
    pub run: usize,
}

impl ResultRow {
    pub fn new(case: Case, stamp: &Stamp, git_rev: &str, run: usize) -> Self {
        ResultRow {
            case: case.case,
            input: case.input,
            expected: case.expected,
            actual: case.actual,
            pass: case.pass,
            latency_ms: case.latency_ms,
            model: stamp.model.clone(),
            digest: stamp.digest.clone(),
            ollama_version: stamp.ollama_version.clone(),
            git_rev: git_rev.to_string(),
            run,
        }
    }
}

/// `RADIOBOX_EVAL_RUNS` value → run count (default and floor 1).
pub fn eval_runs(raw: Option<&str>) -> usize {
    raw.and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1)
}

/// Eval output base: `RADIOBOX_EVAL_OUT_DIR` if set, else the gitignored
/// workspace `target/evals` (same base as the routing matrix).
pub fn resolve_eval_out_dir(override_dir: Option<std::ffi::OsString>) -> PathBuf {
    match override_dir {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("evals"),
    }
}

/// Write rows as JSONL to `<base>/<harness>/<unix_secs>.jsonl`.
pub fn write_results(base: &Path, harness: &str, rows: &[ResultRow]) -> std::io::Result<PathBuf> {
    let dir = base.join(harness);
    std::fs::create_dir_all(&dir)?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut path = dir.join(format!("{secs}.jsonl"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{secs}-{n}.jsonl"));
        n += 1;
    }
    let mut out = String::new();
    for row in rows {
        out.push_str(&serde_json::to_string(row).map_err(std::io::Error::other)?);
        out.push('\n');
    }
    std::fs::write(&path, out)?;
    Ok(path)
}

/// Run the corpus `runs` times through `runner(run_index)` and stamp
/// every case with its run index.
pub async fn run_repeated<F, Fut>(
    runs: usize,
    stamp: &Stamp,
    git_rev: &str,
    mut runner: F,
) -> Vec<ResultRow>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Vec<Case>>,
{
    let mut rows = Vec::new();
    for run in 0..runs {
        for case in runner(run).await {
            rows.push(ResultRow::new(case, stamp, git_rev, run));
        }
    }
    rows
}

/// Per corpus row (first-seen order) as `(case, input, n)`: how many
/// runs disagreed with that row's modal `(actual, pass)` outcome, so
/// `n <= runs - 1`. 0 = stable.
pub fn disagreements(rows: &[ResultRow]) -> Vec<(usize, String, usize)> {
    let mut order: Vec<(usize, &str)> = Vec::new();
    let mut outcomes: std::collections::HashMap<usize, Vec<(&str, bool)>> = Default::default();
    for r in rows {
        let e = outcomes.entry(r.case).or_default();
        if e.is_empty() {
            order.push((r.case, r.input.as_str()));
        }
        e.push((r.actual.as_str(), r.pass));
    }
    order
        .into_iter()
        .map(|(case, input)| {
            let outs = &outcomes[&case];
            let modal = outs
                .iter()
                .map(|o| outs.iter().filter(|x| *x == o).count())
                .max()
                .unwrap_or(0);
            (case, input.to_string(), outs.len() - modal)
        })
        .collect()
}

/// Human summary of [`disagreements`]: only the flaky rows are listed.
pub fn flakiness_summary(rows: &[ResultRow], runs: usize) -> String {
    let flaky: Vec<_> = disagreements(rows)
        .into_iter()
        .filter(|(_, _, n)| *n > 0)
        .collect();
    let mut s = format!("flakiness over {runs} run(s): {} flaky row(s)", flaky.len());
    for (case, input, n) in flaky {
        s.push_str(&format!("\n  row {case}: {n}/{runs} runs disagreed: {input:?}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp() -> Stamp {
        Stamp {
            ollama_version: "0.40.15".into(),
            model: "gemma4:e4b-nvfp4".into(),
            digest: "64af8205368d".into(),
        }
    }

    fn case(idx: usize, input: &str, actual: &str, pass: bool) -> Case {
        Case {
            case: idx,
            input: input.into(),
            expected: "play_live_radio".into(),
            actual: actual.into(),
            pass,
            latency_ms: 42,
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "radiobox-results-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn read_back(path: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn writer_emits_one_row_per_case_with_all_fields() {
        let base = tmp("shape");
        let rows = vec![
            ResultRow::new(
                case(0, "play radio 4", "play_live_radio", true),
                &stamp(),
                "abc123",
                0,
            ),
            ResultRow::new(case(1, "stop", "(no tool call)", false), &stamp(), "abc123", 1),
        ];
        let path = write_results(&base, "corpus_replay", &rows).unwrap();
        assert!(path.starts_with(base.join("corpus_replay")));
        assert_eq!(path.extension().unwrap(), "jsonl");
        let got = read_back(&path);
        assert_eq!(got.len(), 2);
        let mut keys: Vec<_> = got[0].as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "actual",
                "case",
                "digest",
                "expected",
                "git_rev",
                "input",
                "latency_ms",
                "model",
                "ollama_version",
                "pass",
                "run"
            ]
        );
        assert_eq!(got[0]["input"], "play radio 4");
        assert_eq!(got[0]["pass"], true);
        assert_eq!(got[0]["latency_ms"], 42);
        assert_eq!(got[1]["run"], 1);
        assert_eq!(got[1]["case"], 1);
        assert_eq!(got[1]["actual"], "(no tool call)");
    }

    #[test]
    fn rows_carry_the_stamp() {
        let base = tmp("stamp");
        let rev = git_rev();
        assert!(!rev.is_empty());
        let rows = vec![ResultRow::new(case(0, "x", "y", false), &stamp(), &rev, 0)];
        let got = read_back(&write_results(&base, "eval_corpus", &rows).unwrap());
        assert_eq!(got[0]["model"], "gemma4:e4b-nvfp4");
        assert_eq!(got[0]["digest"], "64af8205368d");
        assert_eq!(got[0]["ollama_version"], "0.40.15");
        assert_eq!(got[0]["git_rev"], rev.as_str());
    }

    #[test]
    fn eval_runs_defaults_to_one() {
        assert_eq!(eval_runs(None), 1);
        assert_eq!(eval_runs(Some("")), 1);
        assert_eq!(eval_runs(Some("0")), 1);
        assert_eq!(eval_runs(Some("nope")), 1);
        assert_eq!(eval_runs(Some("3")), 3);
    }

    #[test]
    fn out_dir_honours_override_else_workspace_target_evals() {
        assert!(resolve_eval_out_dir(None).ends_with("target/evals"));
        assert_eq!(
            resolve_eval_out_dir(Some("/tmp/x".into())),
            PathBuf::from("/tmp/x")
        );
    }

    /// A fake runner that disagrees with itself on purpose: "flaky" flips
    /// on run 1 of 3, "stable" never moves. Goes through the real N-run
    /// loop and the real file writer.
    #[tokio::test]
    async fn flakiness_counts_disagreeing_runs_from_a_fake_runner() {
        let rows = run_repeated(3, &stamp(), "abc", |run| async move {
            vec![
                case(0, "stable", "play_live_radio", true),
                if run == 1 {
                    case(1, "flaky", "now_playing", false)
                } else {
                    case(1, "flaky", "play_live_radio", true)
                },
            ]
        })
        .await;
        assert_eq!(rows.len(), 6);
        let runs: Vec<_> = rows.iter().map(|r| r.run).collect();
        assert_eq!(runs, [0, 0, 1, 1, 2, 2]);

        let base = tmp("flaky");
        let path = write_results(&base, "corpus_replay", &rows).unwrap();
        let back: Vec<ResultRow> = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            disagreements(&back),
            vec![(0, "stable".to_string(), 0), (1, "flaky".to_string(), 1)]
        );
        let summary = flakiness_summary(&back, 3);
        assert!(summary.contains("1 flaky row(s)"), "{summary}");
        assert!(
            summary.contains("row 1: 1/3 runs disagreed: \"flaky\""),
            "{summary}"
        );
        assert!(!summary.contains("\"stable\""), "{summary}");
    }

    /// The replay corpus repeats utterances ("Stop." is 10 rows). Each row
    /// keeps its own count: two "Stop." rows that route differently from
    /// each other but consistently across runs are stable, and a flip on
    /// one of them is attributed to that row only.
    #[tokio::test]
    async fn duplicate_inputs_are_counted_per_row_not_per_string() {
        let runs = 3;
        let rows = run_repeated(runs, &stamp(), "abc", |run| async move {
            vec![
                case(0, "Stop.", "stop", true),
                case(1, "Stop.", "(no tool call)", false),
                if run == 2 {
                    case(2, "Stop.", "now_playing", false)
                } else {
                    case(2, "Stop.", "stop", true)
                },
            ]
        })
        .await;
        let d = disagreements(&rows);
        assert_eq!(
            d,
            vec![
                (0, "Stop.".to_string(), 0),
                (1, "Stop.".to_string(), 0),
                (2, "Stop.".to_string(), 1),
            ]
        );
        assert!(d.iter().all(|(_, _, n)| *n <= runs - 1));
        let summary = flakiness_summary(&rows, runs);
        assert!(summary.contains("1 flaky row(s)"), "{summary}");
        assert!(summary.contains("row 2: 1/3 runs disagreed"), "{summary}");
        assert!(!summary.contains("row 0"), "{summary}");
        assert!(!summary.contains("row 1"), "{summary}");
    }

    #[test]
    fn parses_real_ollama_bodies() {
        assert_eq!(
            parse_version(r#"{"version":"0.40.15"}"#).unwrap(),
            "0.40.15"
        );
        let tags = r#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b","digest":"500a"},
            {"name":"gemma4:e4b-nvfp4","model":"gemma4:e4b-nvfp4","digest":"64af8205368d99"}]}"#;
        assert_eq!(
            parse_digest(tags, "gemma4:e4b-nvfp4").unwrap(),
            "64af8205368d99"
        );
        assert!(parse_digest(tags, "missing:model").is_err());
    }

    #[tokio::test]
    async fn live_stamp_times_out_on_a_wedged_ollama() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let started = std::time::Instant::now();
        let res = live_stamp(&url, "gemma4:e4b-nvfp4", Duration::from_millis(300)).await;
        assert!(res.is_err(), "wedged Ollama must error");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
        drop(listener);
    }
}
