//! Quick A/B benchmark: gemma4:e4b vs gemma4:e4b-nvfp4 against local Ollama.
//!
//! Uses the production system prompt + tool schema via `radiobox_voice::intent`
//! so the comparison reflects the real voice.intent payload shape.
//!
//! Usage:
//!   OLLAMA_BASE_URL=http://127.0.0.1:11434 \
//!     cargo run -p radiobox-voice --example bench_nvfp4 --release
//!
//! Output: per-iteration timings + median/p95 per model.
use std::time::Instant;

use radiobox_voice::{intent, Input, VoiceConfig};

const ITERATIONS: usize = 5;
const PROMPTS: &[&str] = &[
    "play Radio 4",
    "stop",
    "play Radio 4",
    "stop",
    "play Radio 4",
];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let base = std::env::var("OLLAMA_BASE_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string());
    let models = ["gemma4:e4b", "gemma4:e4b-nvfp4"];

    println!("ollama: {base}");
    println!("iterations per model: {ITERATIONS}");
    println!();

    let mut all: Vec<(String, Vec<u128>)> = Vec::new();
    for model in models {
        println!("=== {model} ===");
        let cfg = VoiceConfig {
            ollama_base_url: base.clone(),
            model: model.to_string(),
            keep_alive: "24h".to_string(),
            request_timeout_secs: 120,
        };

        // Warm up: first call loads the model into VRAM/RAM.
        print!("  warmup... ");
        let t = Instant::now();
        match intent(Input::Text("play Radio 4".into()), &cfg).await {
            Ok(r) => println!("{}ms (heard: {})", t.elapsed().as_millis(), r.heard_text),
            Err(e) => {
                println!("ERR: {e}");
                continue;
            }
        }

        let mut times = Vec::new();
        for (i, p) in PROMPTS.iter().take(ITERATIONS).enumerate() {
            let t = Instant::now();
            let r = intent(Input::Text((*p).into()), &cfg).await;
            let ms = t.elapsed().as_millis();
            match r {
                Ok(r) => println!("  [{i}] {ms:>5} ms  '{}' → heard '{}'", p, r.heard_text),
                Err(e) => println!("  [{i}] {ms:>5} ms  '{}' → ERR: {e}", p),
            }
            times.push(ms);
        }
        all.push((model.to_string(), times));
        println!();
    }

    println!("=== summary ===");
    for (model, mut times) in all {
        times.sort();
        let n = times.len();
        if n == 0 {
            println!("  {model:24} no data");
            continue;
        }
        let p50 = times[n / 2];
        let p95 = times[(((n as f64) * 0.95) as usize).min(n - 1)];
        let mean = times.iter().sum::<u128>() / n as u128;
        let min = times[0];
        let max = times[n - 1];
        println!(
            "  {model:24} n={n} min={min}ms p50={p50}ms mean={mean}ms p95={p95}ms max={max}ms"
        );
    }
    Ok(())
}
