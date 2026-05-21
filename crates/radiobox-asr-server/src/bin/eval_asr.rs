//! Change-scoped ASR eval harness for openspec/changes/bump-asr-to-small-en.
//!
//! Reads one or more TOML manifests of `[[entry]] file = ..., transcript = ...`
//! pairs, POSTs each WAV to a running radiobox-asr-server, and emits per-call
//! `(file, expected, actual, dur_ms, exact_match, normalized_match)` rows.
//! Loops twice — first pass discarded as warm-up; second pass recorded.
//!
//! Build: `cargo build -p radiobox-asr-server --bin eval-asr --features eval-harness`
//! Run:   `cargo run  -p radiobox-asr-server --bin eval-asr --features eval-harness -- \
//!           --manifest sounds/manifest.toml \
//!           --manifest openspec/changes/bump-asr-to-small-en/eval-manifest.toml \
//!           --server http://192.168.1.117:8645`

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Parser;
use radiobox_asr_client::{transcribe, AsrClientError};
use serde::Deserialize;

#[derive(Parser, Debug)]
#[command(about = "ASR-only eval harness: measure decode latency and transcript accuracy")]
struct Args {
    /// TOML manifest path (repeatable). Each entry needs `file` and `transcript`.
    #[arg(long, required = true)]
    manifest: Vec<PathBuf>,

    /// ASR server origin URL.
    #[arg(long, default_value = "http://192.168.1.117:8645")]
    server: String,

    /// Per-call timeout in milliseconds. Default matches the deployed
    /// orchestrator `RADIOBOX_ASR_TIMEOUT_MS=1500`, so the harness reproduces
    /// the production ceiling and a call that would time out in production
    /// times out here too. Bump higher only when explicitly probing tail
    /// behaviour beyond the deployed ceiling.
    #[arg(long, default_value_t = 1500)]
    timeout_ms: u64,

    /// Skip the warm-up pass (record only one loop). Use only for debug runs.
    #[arg(long)]
    no_warmup: bool,
}

#[derive(Deserialize, Debug)]
struct Manifest {
    #[serde(default, rename = "entry")]
    entries: Vec<Entry>,
}

#[derive(Deserialize, Debug, Clone)]
struct Entry {
    file: String,
    /// Ground-truth transcript. Entries without one are skipped.
    #[serde(default)]
    transcript: Option<String>,
}

#[derive(Debug)]
struct CallResult {
    file: PathBuf,
    expected: String,
    actual: Result<String, String>,
    server_dur_ms: Option<u32>,
    wall_dur_ms: u128,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let args = Args::parse();

    let mut entries: Vec<(PathBuf, Entry)> = Vec::new();
    for manifest_path in &args.manifest {
        let abs = manifest_path
            .canonicalize()
            .with_context(|| format!("manifest not found: {}", manifest_path.display()))?;
        let dir = abs.parent().unwrap_or_else(|| Path::new("."));
        let text = fs::read_to_string(&abs).with_context(|| format!("read {}", abs.display()))?;
        let manifest: Manifest =
            toml::from_str(&text).with_context(|| format!("parse {}", abs.display()))?;
        eprintln!(
            "loaded {} ({} entries)",
            abs.display(),
            manifest.entries.len()
        );
        for e in manifest.entries {
            if e.transcript.is_none() {
                continue;
            }
            let wav_path = dir.join(&e.file);
            entries.push((wav_path, e));
        }
    }

    eprintln!(
        "graded entries: {} (entries without `transcript` skipped)",
        entries.len()
    );

    if entries.is_empty() {
        anyhow::bail!("no graded entries — nothing to do");
    }

    // Warm-up pass: results discarded. Skipped if --no-warmup.
    if !args.no_warmup {
        eprintln!("warm-up pass ({} calls, discarded)", entries.len());
        for (wav_path, entry) in &entries {
            let _ = run_one(&args.server, args.timeout_ms, wav_path, entry).await;
        }
    }

    eprintln!("recording pass ({} calls)", entries.len());
    println!(
        "file,expected,actual,server_dur_ms,wall_dur_ms,verbatim_match,normalized_match,error"
    );

    let mut results: Vec<CallResult> = Vec::with_capacity(entries.len());
    for (wav_path, entry) in &entries {
        let r = run_one(&args.server, args.timeout_ms, wav_path, entry).await;
        emit_csv(&r);
        results.push(r);
    }

    let total = results.len();
    let ok: Vec<&CallResult> = results.iter().filter(|r| r.actual.is_ok()).collect();
    let timeouts = results
        .iter()
        .filter(|r| matches!(&r.actual, Err(msg) if msg.starts_with("timeout(")))
        .count();
    let other_errors = results.len() - ok.len() - timeouts;
    let verbatim_passes = results
        .iter()
        .filter(|r| match &r.actual {
            Ok(a) => normalize(a) == normalize(&r.expected) && a.eq_ignore_ascii_case(&r.expected),
            Err(_) => false,
        })
        .count();
    let norm_passes = results
        .iter()
        .filter(|r| match &r.actual {
            Ok(a) => normalize(a) == normalize(&r.expected),
            Err(_) => false,
        })
        .count();

    let mut server_durs: Vec<u32> = ok.iter().filter_map(|r| r.server_dur_ms).collect();
    server_durs.sort_unstable();
    let p50 = percentile(&server_durs, 50.0);
    let p95 = percentile(&server_durs, 95.0);

    let timeout_rate = timeouts as f64 / total as f64;

    eprintln!();
    eprintln!("=== summary ===");
    eprintln!("calls: {total}");
    eprintln!(
        "ok responses: {} ({:.1}%)",
        ok.len(),
        100.0 * ok.len() as f64 / total as f64
    );
    eprintln!(
        "timeouts    : {timeouts}/{total} ({:.1}%) — at client_timeout_ms={}",
        100.0 * timeout_rate,
        args.timeout_ms,
    );
    if other_errors > 0 {
        eprintln!("other errors: {other_errors}");
    }
    eprintln!(
        "normalized match: {norm_passes}/{total} ({:.1}%)",
        100.0 * norm_passes as f64 / total as f64
    );
    eprintln!(
        "verbatim match  : {verbatim_passes}/{total} ({:.1}%) — exact case + punctuation",
        100.0 * verbatim_passes as f64 / total as f64
    );
    eprintln!(
        "server dur_ms — p50={} p95={} (over {} ok calls; timeouts excluded)",
        p50.map(|v| v.to_string()).unwrap_or_else(|| "n/a".into()),
        p95.map(|v| v.to_string()).unwrap_or_else(|| "n/a".into()),
        server_durs.len(),
    );

    // Gate signals — see openspec/changes/bump-asr-to-small-en/tasks.md group 4.
    // The p95 figure above is computed over the ok population only; high
    // timeout rate is the *other* gate signal and is reported separately so
    // an operator reading this summary cannot miss it.
    eprintln!();
    eprintln!("=== gate ===");
    let p50_ok = p50.map(|v| v <= 1300).unwrap_or(false);
    let p95_ok = p95.map(|v| v <= 1500).unwrap_or(false);
    let timeout_ok = timeout_rate <= 0.15;
    eprintln!(
        "warm p50 ≤ 1300 ms: {} ({})",
        if p50_ok { "PASS" } else { "FAIL" },
        p50.map(|v| format!("{} ms", v))
            .unwrap_or_else(|| "n/a".into()),
    );
    eprintln!(
        "warm p95 ≤ 1500 ms: {} ({})",
        if p95_ok { "PASS" } else { "FAIL" },
        p95.map(|v| format!("{} ms", v))
            .unwrap_or_else(|| "n/a".into()),
    );
    eprintln!(
        "timeout rate ≤ 15%: {} ({:.1}%)",
        if timeout_ok { "PASS" } else { "FAIL" },
        100.0 * timeout_rate,
    );
    let gate = p50_ok && p95_ok && timeout_ok;
    eprintln!(
        "=> overall: {}",
        if gate {
            "PASS"
        } else {
            "FAIL (abort and rollback per tasks.md 4.2)"
        }
    );

    Ok(())
}

async fn run_one(server: &str, timeout_ms: u64, wav_path: &Path, entry: &Entry) -> CallResult {
    let expected = entry.transcript.clone().unwrap_or_default();
    let wav = match fs::read(wav_path) {
        Ok(w) => w,
        Err(e) => {
            return CallResult {
                file: wav_path.to_path_buf(),
                expected,
                actual: Err(format!("read error: {e}")),
                server_dur_ms: None,
                wall_dur_ms: 0,
            };
        }
    };

    let turn_id = uuid::Uuid::new_v4().to_string();
    let started = Instant::now();
    let result = transcribe(server, &wav, &turn_id, timeout_ms).await;
    let wall_dur_ms = started.elapsed().as_millis();

    match result {
        Ok(resp) => CallResult {
            file: wav_path.to_path_buf(),
            expected,
            actual: Ok(resp.transcript),
            server_dur_ms: Some(resp.dur_ms),
            wall_dur_ms,
        },
        Err(e) => {
            let msg = match e {
                AsrClientError::Timeout { timeout_ms } => format!("timeout({timeout_ms}ms)"),
                AsrClientError::Unavailable { message, .. } => format!("unavailable: {message}"),
                AsrClientError::ServerError { code, message } => {
                    format!("server_error({code:?}): {message}")
                }
                AsrClientError::InvalidResponse(m) => format!("invalid_response: {m}"),
            };
            CallResult {
                file: wav_path.to_path_buf(),
                expected,
                actual: Err(msg),
                server_dur_ms: None,
                wall_dur_ms,
            }
        }
    }
}

fn emit_csv(r: &CallResult) {
    let file_basename = r
        .file
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let (actual_cell, error_cell) = match &r.actual {
        Ok(s) => (s.clone(), String::new()),
        Err(e) => (String::new(), e.clone()),
    };
    // verbatim_match: case-folded equality on the raw strings (preserves
    // punctuation differences). normalized_match: punctuation stripped,
    // whitespace collapsed, wake-word prefix dropped.
    let verbatim = !actual_cell.is_empty()
        && normalize(&actual_cell) == normalize(&r.expected)
        && actual_cell.eq_ignore_ascii_case(&r.expected);
    let norm = !actual_cell.is_empty() && normalize(&actual_cell) == normalize(&r.expected);
    println!(
        "{},{},{},{},{},{},{},{}",
        csv_escape(&file_basename),
        csv_escape(&r.expected),
        csv_escape(&actual_cell),
        r.server_dur_ms.map(|v| v.to_string()).unwrap_or_default(),
        r.wall_dur_ms,
        verbatim,
        norm,
        csv_escape(&error_cell),
    );
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Lowercase, strip punctuation, collapse whitespace, drop leading wake-word
/// prefixes ("hey jarvis,", "jarvis,") so prefix variation doesn't cost a
/// pass. Wake-word presence/absence is a wakeword-routing concern, not an
/// ASR-accuracy concern.
fn normalize(s: &str) -> String {
    let lowered = s.to_lowercase();
    let stripped: String = lowered
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    // Strip wake-word prefix variants.
    let trimmed = collapsed
        .strip_prefix("hey jarvis ")
        .or_else(|| collapsed.strip_prefix("jarvis "))
        .unwrap_or(&collapsed);
    trimmed.to_string()
}

fn percentile(sorted: &[u32], pct: f64) -> Option<u32> {
    if sorted.is_empty() {
        return None;
    }
    let idx = ((pct / 100.0) * (sorted.len() as f64 - 1.0)).round() as usize;
    sorted.get(idx).copied()
}
