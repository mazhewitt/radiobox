//! Offline trainer for the picker classifier.
//!
//! Reads `sounds/manifest.toml`, maps each entry's `tool` to its owning
//! skill, tokenises the transcript, fits a TF-IDF + multinomial logistic
//! regression model via SGD, and writes the resulting weights to
//! `crates/radiobox-orchestrator/data/picker_weights.json`.
//!
//! Run from the workspace root:
//! ```
//! cargo run -p radiobox-orchestrator --example train_picker
//! ```
//!
//! Not wired into CI — picker weights are committed; this example is
//! rerun by hand when the corpus changes meaningfully.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

/// Second training source: a directory of `radiobox.activation/v1` JSON
/// files captured on the Pi/UTM (see `crates/radiobox-orchestrator/src/activations.rs`).
/// Each row contributes `(asr.transcript, intent.command → skill)` to the
/// training set. Rows with no transcript or no command are skipped.
///
/// Defaults to the curated in-repo corpus under
/// `crates/radiobox-orchestrator/data/activations-corpus/`. Some rows in
/// that corpus carry a `_relabel_note` field — those have had `intent.command`
/// corrected by hand to reflect the user's actual intent (the system's
/// dispatched command isn't always right). Override the path with
/// `RADIOBOX_ACTIVATIONS_TRAIN_DIR=/path/to/dir`. Set to empty string to
/// train on the manifest only.
const ACTIVATIONS_DIR_ENV: &str = "RADIOBOX_ACTIVATIONS_TRAIN_DIR";
const DEFAULT_ACTIVATIONS_SUBDIR: &str = "data/activations-corpus";

/// Manifest schema — only the fields we consume.
#[derive(Debug, Deserialize)]
struct Manifest {
    entry: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    tool: String,
    transcript: String,
    /// Negative test cases (`expect_unresolved = true`) are nonsense
    /// inputs the eval matrix uses to verify failure paths — e.g.
    /// `"Play Station Xyzzy"`, `"Play Six Music album"`. They are NOT
    /// real user intents; including them in training pollutes the vocab
    /// (`xyzzy` ends up a bbc-class indicator) and confidently misroutes
    /// real garbage-y inputs. Filtered out below.
    #[serde(default)]
    expect_unresolved: bool,
}

const CLASSES: &[&str] = &[
    "weather",
    "bbc",
    "timer",
    "shopping-list",
    "llm_fallthrough",
    "maths",
    "waste-collection",
];

fn skill_for_tool(tool: &str) -> &'static str {
    match tool {
        // Real tool names from `sounds/manifest.toml` and Pi activations.
        "weather_query" => "weather",
        "play_live_radio" | "play_audio" | "search_bbc_sounds" => "bbc",
        "start_timer" | "cancel_timer" | "pause_timer" | "resume_timer" | "extend_timer"
        | "query_timer" => "timer",
        "add_to_shopping_list" => "shopping-list",
        "calculate" | "convert" => "maths",
        "waste_collection_query" => "waste-collection",
        // Class-name shortcuts: convenient for hand-written rows in
        // `sounds/picker_aug.csv` where the user just wants to say "this
        // utterance trains the bbc class" without picking a specific tool.
        "weather" | "bbc" | "timer" | "shopping-list" | "llm_fallthrough" | "maths"
        | "waste-collection" => match tool {
            "weather" => "weather",
            "bbc" => "bbc",
            "timer" => "timer",
            "shopping-list" => "shopping-list",
            "maths" => "maths",
            "waste-collection" => "waste-collection",
            _ => "llm_fallthrough",
        },
        // playback_control, now_playing, stop_everything → aggregator/fallthrough.
        _ => "llm_fallthrough",
    }
}

fn tokenise(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

fn main() -> Result<()> {
    // Locate manifest relative to crate manifest dir.
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let manifest_path = crate_dir
        .parent()
        .context("expected crates/ parent")?
        .parent()
        .context("expected workspace root")?
        .join("sounds")
        .join("manifest.toml");

    eprintln!("[train] reading {}", manifest_path.display());
    let raw = fs::read_to_string(&manifest_path)
        .with_context(|| format!("read {}", manifest_path.display()))?;
    let manifest: Manifest = toml::from_str(&raw).context("parse manifest.toml")?;

    // Build (label_idx, tokens) pairs.
    let class_idx: HashMap<&str, usize> =
        CLASSES.iter().enumerate().map(|(i, &c)| (c, i)).collect();

    let total_entries = manifest.entry.len();
    let mut skipped = 0usize;
    let mut examples: Vec<(usize, Vec<String>)> = manifest
        .entry
        .iter()
        .filter(|e| {
            if e.expect_unresolved {
                skipped += 1;
                eprintln!(
                    "[train] skipping negative-test entry: tool={} transcript={:?}",
                    e.tool, e.transcript
                );
                false
            } else {
                true
            }
        })
        .map(|e| {
            let label = class_idx[skill_for_tool(&e.tool)];
            (label, tokenise(&e.transcript))
        })
        .collect();

    let manifest_count = examples.len();

    // Second source: synthetic paraphrase augmentation (no WAVs).
    // See sounds/picker_aug.csv — header `tool,transcript`, one row per
    // example. CSV (not TOML) so it's spreadsheet-friendly for bulk edits.
    // Optional; skipped silently if absent.
    let aug_path = crate_dir
        .parent()
        .context("expected crates/ parent")?
        .parent()
        .context("expected workspace root")?
        .join("sounds")
        .join("picker_aug.csv");
    let aug_added = if aug_path.exists() {
        eprintln!("[train] reading aug: {}", aug_path.display());
        let raw = fs::read_to_string(&aug_path)
            .with_context(|| format!("read {}", aug_path.display()))?;
        let before = examples.len();
        for (lineno, row) in parse_aug_csv(&raw)?.into_iter().enumerate() {
            let label_class = skill_for_tool(&row.tool);
            let label = *class_idx.get(label_class).with_context(|| {
                format!(
                    "picker_aug.csv line {}: tool {:?} → unknown class {:?}",
                    lineno + 2,
                    row.tool,
                    label_class
                )
            })?;
            examples.push((label, tokenise(&row.transcript)));
        }
        let added = examples.len() - before;
        eprintln!("[train] aug added {} examples", added);
        added
    } else {
        eprintln!(
            "[train] no picker_aug.csv at {}; skipping",
            aug_path.display()
        );
        0
    };

    // Third source: in-repo activations corpus (or override via env).
    let activations_dir = match std::env::var(ACTIVATIONS_DIR_ENV) {
        Ok(s) if s.is_empty() => None,
        Ok(s) => Some(PathBuf::from(s)),
        Err(_) => Some(crate_dir.join(DEFAULT_ACTIVATIONS_SUBDIR)),
    };
    let activations_added = if let Some(dir) = activations_dir {
        eprintln!("[train] reading activations dir: {}", dir.display());
        let added = load_activations(&dir, &class_idx, &mut examples)?;
        eprintln!("[train] activations added {} examples", added);
        added
    } else {
        eprintln!("[train] {ACTIVATIONS_DIR_ENV} set to empty; training on manifest only");
        0
    };

    eprintln!(
        "[train] n_examples={} (manifest={}, aug={}, activations={}, skipped {} negative-test entries from {} manifest total)",
        examples.len(),
        manifest_count,
        aug_added,
        activations_added,
        skipped,
        total_entries,
    );
    let per_class_count: Vec<usize> = (0..CLASSES.len())
        .map(|k| examples.iter().filter(|(l, _)| *l == k).count())
        .collect();
    for (k, c) in CLASSES.iter().zip(per_class_count.iter()) {
        eprintln!("[train]   class={k:<18} count={c}");
    }

    // Build vocab from all tokens; drop singletons (too noisy).
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, toks) in &examples {
        // Doc frequency: each token counted once per doc.
        let seen: HashSet<&String> = toks.iter().collect();
        for t in seen {
            *counts.entry(t.clone()).or_insert(0) += 1;
        }
    }
    let mut vocab: Vec<String> = counts
        .iter()
        .filter(|(_, c)| **c >= 1)
        .map(|(t, _)| t.clone())
        .collect();
    vocab.sort();
    let vocab_idx: HashMap<&String, usize> =
        vocab.iter().enumerate().map(|(i, t)| (t, i)).collect();
    eprintln!("[train] vocab_size={}", vocab.len());

    // IDF: log((N + 1) / (df + 1)) + 1   (sklearn smoothed default).
    let n_docs = examples.len() as f32;
    let idf: Vec<f32> = vocab
        .iter()
        .map(|t| {
            let df = counts[t] as f32;
            ((n_docs + 1.0) / (df + 1.0)).ln() + 1.0
        })
        .collect();

    // Build feature matrix: per example, normalised TF-IDF.
    let n_features = vocab.len();
    let n_classes = CLASSES.len();
    let xs: Vec<Vec<f32>> = examples
        .iter()
        .map(|(_, toks)| tfidf_vector(toks, &vocab_idx, &idf, n_features))
        .collect();
    let ys: Vec<usize> = examples.iter().map(|(l, _)| *l).collect();

    // Train multinomial logistic regression via SGD with L2.
    let mut weights = vec![vec![0f32; n_features]; n_classes];
    let mut intercepts = vec![0f32; n_classes];
    let epochs = 600;
    let lr = 0.5_f32;
    let l2 = 1e-4_f32;
    for epoch in 0..epochs {
        let mut loss_sum = 0f32;
        for (x, &y) in xs.iter().zip(ys.iter()) {
            let logits = forward(&weights, &intercepts, x);
            let probs = softmax(&logits);
            loss_sum += -probs[y].max(1e-12).ln();
            // gradient per class: (prob[k] - one_hot[k]) * x
            for k in 0..n_classes {
                let target = if k == y { 1.0 } else { 0.0 };
                let grad = probs[k] - target;
                for (i, xi) in x.iter().enumerate() {
                    if *xi != 0.0 {
                        weights[k][i] -= lr * (grad * xi + l2 * weights[k][i]);
                    }
                }
                intercepts[k] -= lr * grad;
            }
        }
        if epoch == 0 || (epoch + 1) % 100 == 0 {
            eprintln!(
                "[train] epoch={:>4} mean_loss={:.4}",
                epoch + 1,
                loss_sum / xs.len() as f32
            );
        }
    }

    // Quick accuracy on the training set (sanity).
    let mut correct = 0usize;
    for (x, &y) in xs.iter().zip(ys.iter()) {
        let logits = forward(&weights, &intercepts, x);
        let argmax = argmax_idx(&logits);
        if argmax == y {
            correct += 1;
        }
    }
    eprintln!(
        "[train] train accuracy: {}/{} ({:.1}%)",
        correct,
        xs.len(),
        100.0 * correct as f32 / xs.len() as f32,
    );

    // Serialise.
    let out_path = crate_dir.join("data").join("picker_weights.json");
    let out = json!({
        "model_kind": "tfidf_lr",
        "vocab": vocab,
        "classes": CLASSES,
        "idf": idf,
        "weights": weights,
        "intercepts": intercepts,
    });
    fs::write(&out_path, serde_json::to_string_pretty(&out)?)
        .with_context(|| format!("write {}", out_path.display()))?;
    eprintln!("[train] wrote {}", out_path.display());
    Ok(())
}

fn tfidf_vector(
    toks: &[String],
    vocab_idx: &HashMap<&String, usize>,
    idf: &[f32],
    n_features: usize,
) -> Vec<f32> {
    let mut tf = vec![0f32; n_features];
    let mut total = 0u32;
    for t in toks {
        total += 1;
        if let Some(&i) = vocab_idx.get(t) {
            tf[i] += 1.0;
        }
    }
    if total == 0 {
        return tf;
    }
    let total_f = total as f32;
    let mut x = vec![0f32; n_features];
    for i in 0..n_features {
        if tf[i] > 0.0 {
            x[i] = (tf[i] / total_f) * idf[i];
        }
    }
    let norm = x.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in x.iter_mut() {
            *v /= norm;
        }
    }
    x
}

fn forward(weights: &[Vec<f32>], intercepts: &[f32], x: &[f32]) -> Vec<f32> {
    weights
        .iter()
        .zip(intercepts.iter())
        .map(|(row, b)| {
            let mut z = *b;
            for (i, xi) in x.iter().enumerate() {
                if *xi != 0.0 {
                    z += row[i] * xi;
                }
            }
            z
        })
        .collect()
}

fn softmax(logits: &[f32]) -> Vec<f32> {
    let max = logits.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let exps: Vec<f32> = logits.iter().map(|z| (z - max).exp()).collect();
    let sum: f32 = exps.iter().sum();
    exps.iter().map(|e| e / sum).collect()
}

fn argmax_idx(logits: &[f32]) -> usize {
    logits
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

struct AugRow {
    tool: String,
    transcript: String,
}

/// Minimal CSV parser for `sounds/picker_aug.csv`. Two columns, header
/// `tool,transcript`. Transcripts are quoted (RFC 4180 style — `""` is an
/// embedded `"`). Skips blank lines and lines starting with `#`. Doesn't
/// handle embedded newlines inside quoted fields — none of our transcripts
/// have any, so the simpler parser stays.
fn parse_aug_csv(raw: &str) -> Result<Vec<AugRow>> {
    let mut rows = Vec::new();
    let mut lines = raw.lines().enumerate();
    // Header line.
    if let Some((_, header)) = lines.next() {
        let header = header.trim();
        if header != "tool,transcript" {
            return Err(anyhow::anyhow!(
                "picker_aug.csv: expected header `tool,transcript`, got {:?}",
                header
            ));
        }
    }
    for (i, line) in lines {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let fields = split_csv_row(line)
            .with_context(|| format!("picker_aug.csv: parse line {} {:?}", i + 1, line))?;
        if fields.len() != 2 {
            return Err(anyhow::anyhow!(
                "picker_aug.csv: line {} expected 2 fields, got {} ({:?})",
                i + 1,
                fields.len(),
                fields
            ));
        }
        rows.push(AugRow {
            tool: fields[0].clone(),
            transcript: fields[1].clone(),
        });
    }
    Ok(rows)
}

fn split_csv_row(line: &str) -> Result<Vec<String>> {
    let mut fields = Vec::new();
    let mut buf = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        match (c, in_quotes) {
            ('"', false) if buf.is_empty() => in_quotes = true,
            ('"', true) => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    buf.push('"');
                } else {
                    in_quotes = false;
                }
            }
            (',', false) => {
                fields.push(std::mem::take(&mut buf));
            }
            (c, _) => buf.push(c),
        }
    }
    if in_quotes {
        return Err(anyhow::anyhow!("unterminated quoted field"));
    }
    fields.push(buf);
    Ok(fields)
}

/// Read every `*.json` activation in `dir`, pull `asr.transcript` as the
/// input and `intent.command` as the tool, and append `(label_idx, tokens)`
/// to `examples`. Rows missing either field are skipped silently (the
/// activations buffer captures wake-false-positives where ASR or routing
/// produced nothing usable). Returns the number of rows added.
fn load_activations(
    dir: &Path,
    class_idx: &HashMap<&str, usize>,
    examples: &mut Vec<(usize, Vec<String>)>,
) -> Result<usize> {
    if !dir.is_dir() {
        eprintln!(
            "[train] activations dir {} does not exist or is not a directory; skipping",
            dir.display()
        );
        return Ok(0);
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("read_dir {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();

    let mut added = 0usize;
    let mut skipped_no_transcript = 0usize;
    let mut skipped_no_command = 0usize;
    for p in &paths {
        let Ok(raw) = fs::read_to_string(p) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let transcript = v
            .pointer("/asr/transcript")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .trim();
        if transcript.is_empty() {
            skipped_no_transcript += 1;
            continue;
        }
        let Some(command) = v.pointer("/intent/command").and_then(|s| s.as_str()) else {
            skipped_no_command += 1;
            continue;
        };
        let label = class_idx[skill_for_tool(command)];
        examples.push((label, tokenise(transcript)));
        added += 1;
    }
    eprintln!(
        "[train] activations: scanned {} files (added {}, skipped {} no-transcript, {} no-command)",
        paths.len(),
        added,
        skipped_no_transcript,
        skipped_no_command,
    );
    Ok(added)
}

#[allow(dead_code)]
fn _unused(_v: Value) {}

#[cfg(test)]
#[path = "support/train_picker_tests.rs"]
mod tests;
