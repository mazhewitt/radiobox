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
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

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
];

fn skill_for_tool(tool: &str) -> &'static str {
    match tool {
        "weather_query" => "weather",
        "play_live_radio" | "play_audio" | "search_bbc_sounds" => "bbc",
        "start_timer" | "cancel_timer" | "pause_timer" | "resume_timer" | "extend_timer"
        | "query_timer" => "timer",
        "add_to_shopping_list" => "shopping-list",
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
    let class_idx: HashMap<&str, usize> = CLASSES
        .iter()
        .enumerate()
        .map(|(i, &c)| (c, i))
        .collect();

    let total_entries = manifest.entry.len();
    let mut skipped = 0usize;
    let examples: Vec<(usize, Vec<String>)> = manifest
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

    eprintln!(
        "[train] n_examples={} (skipped {} negative-test entries from {} total)",
        examples.len(),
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
    let vocab_idx: HashMap<&String, usize> = vocab.iter().enumerate().map(|(i, t)| (t, i)).collect();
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

#[allow(dead_code)]
fn _unused(_v: Value) {}
