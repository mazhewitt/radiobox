//! Evaluate the picker classifier against captured Pi/UTM activations.
//!
//! Reads every `*.json` under `crates/radiobox-orchestrator/data/activations-corpus/`
//! (override with `RADIOBOX_ACTIVATIONS_EVAL_DIR=/path/to/dir`), pulls
//! `asr.transcript` as the input and `intent.command` as the ground-truth tool.
//! Maps the tool to a picker class using the same table the trainer uses,
//! then runs TF-IDF + LR inference using the weights at
//! `crates/radiobox-orchestrator/data/picker_weights.json`.
//!
//! Run:
//! ```
//! cargo run -p radiobox-orchestrator --example eval_picker_on_activations
//! ```

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
struct Weights {
    vocab: Vec<String>,
    classes: Vec<String>,
    idf: Vec<f32>,
    weights: Vec<Vec<f32>>,
    intercepts: Vec<f32>,
}

fn skill_for_tool(tool: &str) -> &'static str {
    match tool {
        "weather_query" => "weather",
        "play_live_radio" | "play_audio" | "search_bbc_sounds" => "bbc",
        "start_timer" | "cancel_timer" | "pause_timer" | "resume_timer" | "extend_timer"
        | "query_timer" => "timer",
        "add_to_shopping_list" => "shopping-list",
        "calculate" | "convert" => "maths",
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

fn predict(
    text: &str,
    w: &Weights,
    vocab_idx: &HashMap<&String, usize>,
) -> (String, f32, u32, u32) {
    let mut tf = vec![0u32; w.idf.len()];
    let mut total = 0u32;
    let mut in_vocab = 0u32;
    for t in tokenise(text) {
        total += 1;
        if let Some(&i) = vocab_idx.get(&t) {
            tf[i] += 1;
            in_vocab += 1;
        }
    }
    if total == 0 || in_vocab == 0 {
        return (
            w.classes.first().cloned().unwrap_or_default(),
            0.0,
            total,
            in_vocab,
        );
    }
    let total_f = total as f32;
    let mut x = vec![0f32; w.idf.len()];
    for (i, &count) in tf.iter().enumerate() {
        if count > 0 {
            x[i] = (count as f32 / total_f) * w.idf[i];
        }
    }
    let norm = x.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in x.iter_mut() {
            *v /= norm;
        }
    }
    let mut logits = vec![0f32; w.classes.len()];
    for (k, row) in w.weights.iter().enumerate() {
        let mut z = w.intercepts[k];
        for (i, &xi) in x.iter().enumerate() {
            if xi != 0.0 {
                z += row[i] * xi;
            }
        }
        logits[k] = z;
    }
    let max = logits.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let exps: Vec<f32> = logits.iter().map(|z| (z - max).exp()).collect();
    let sum: f32 = exps.iter().sum();
    let probs: Vec<f32> = exps.iter().map(|e| e / sum).collect();
    let (best, &p) = probs
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        .unwrap_or((0, &0.0));
    (w.classes[best].clone(), p, total, in_vocab)
}

fn main() -> Result<()> {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let weights_path = crate_dir.join("data").join("picker_weights.json");
    let raw = fs::read_to_string(&weights_path)
        .with_context(|| format!("read {}", weights_path.display()))?;
    let parsed: Value = serde_json::from_str(&raw)?;
    let w: Weights = serde_json::from_value(parsed)?;
    let vocab_idx: HashMap<&String, usize> =
        w.vocab.iter().enumerate().map(|(i, t)| (t, i)).collect();

    let dir = match std::env::var("RADIOBOX_ACTIVATIONS_EVAL_DIR") {
        Ok(s) if !s.is_empty() => PathBuf::from(s),
        _ => crate_dir.join("data").join("activations-corpus"),
    };
    eprintln!("[eval] weights: {}", weights_path.display());
    eprintln!("[eval] activations: {}", dir.display());
    eprintln!(
        "[eval] vocab_size={} classes={:?}",
        w.vocab.len(),
        w.classes
    );

    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();

    let mut rows: Vec<(String, String, String, String, f32, u32, u32)> = Vec::new();
    let mut skipped_no_transcript = 0;
    let mut skipped_no_command = 0;
    for p in &paths {
        let raw = match fs::read_to_string(p) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let v: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => continue,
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
        let command = v.pointer("/intent/command").and_then(|s| s.as_str());
        let Some(command) = command else {
            skipped_no_command += 1;
            continue;
        };
        let truth = skill_for_tool(command).to_string();
        let (pred, conf, total, iv) = predict(transcript, &w, &vocab_idx);
        rows.push((
            p.file_name().unwrap().to_string_lossy().to_string(),
            transcript.to_string(),
            command.to_string(),
            truth,
            conf,
            total,
            iv,
        ));
        let _ = pred;
    }

    // Need pred too for confusion matrix — redo with pred.
    let mut rows2: Vec<(String, String, String, String, String, f32, u32, u32)> = Vec::new();
    for r in &rows {
        let (pred, conf, total, iv) = predict(&r.1, &w, &vocab_idx);
        rows2.push((
            r.0.clone(),
            r.1.clone(),
            r.2.clone(),
            r.3.clone(),
            pred,
            conf,
            total,
            iv,
        ));
    }

    println!(
        "\n{:<48}  {:<5}  {:<5}  {:<6}  {:<18}  {:<18}  conf",
        "file", "tok", "iv", "match", "truth", "pred"
    );
    println!("{}", "-".repeat(120));
    let mut correct = 0;
    let mut subthresh = 0;
    let threshold: f32 = 0.7;
    let mut by_truth: HashMap<String, (u32, u32)> = HashMap::new();
    let mut confusion: HashMap<(String, String), u32> = HashMap::new();
    for (file, transcript, _cmd, truth, pred, conf, total, iv) in &rows2 {
        let ok = truth == pred;
        if ok {
            correct += 1;
        }
        if *conf < threshold {
            subthresh += 1;
        }
        let entry = by_truth.entry(truth.clone()).or_insert((0, 0));
        entry.0 += 1;
        if ok {
            entry.1 += 1;
        }
        *confusion.entry((truth.clone(), pred.clone())).or_insert(0) += 1;
        let mark = if ok { "✓" } else { "✗" };
        let short_file = file
            .split('_')
            .next_back()
            .unwrap_or(file)
            .trim_end_matches(".json");
        println!(
            "{:<48}  {:>3}    {:>3}    {:<6}  {:<18}  {:<18}  {:.2}  | {}",
            short_file, total, iv, mark, truth, pred, conf, transcript
        );
    }
    println!();
    println!(
        "scored {} rows (skipped {} no-transcript, {} no-command)",
        rows2.len(),
        skipped_no_transcript,
        skipped_no_command
    );
    println!(
        "accuracy: {}/{} ({:.1}%); sub-threshold (conf<{:.2}): {} ({:.1}%)",
        correct,
        rows2.len(),
        100.0 * correct as f32 / rows2.len().max(1) as f32,
        threshold,
        subthresh,
        100.0 * subthresh as f32 / rows2.len().max(1) as f32,
    );

    println!("\nper-class:");
    let mut keys: Vec<_> = by_truth.keys().cloned().collect();
    keys.sort();
    for k in &keys {
        let (total, ok) = by_truth[k];
        println!(
            "  {:<18}  {:>3}/{:<3}  ({:.1}%)",
            k,
            ok,
            total,
            100.0 * ok as f32 / total.max(1) as f32
        );
    }

    println!("\nconfusion (truth → pred  count):");
    let mut conf_keys: Vec<_> = confusion.keys().cloned().collect();
    conf_keys.sort();
    for (truth, pred) in &conf_keys {
        let c = confusion[&(truth.clone(), pred.clone())];
        let mark = if truth == pred { " " } else { "*" };
        println!("  {} {:<18} → {:<18} {}", mark, truth, pred, c);
    }

    Ok(())
}
