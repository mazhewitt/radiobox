//! Probe a handful of utterances N times each against the aggregator
//! prompt under the prod `think` regime, printing the tool pick per run.
//!
//! For chasing per-utterance routing stability (the KV-cache session
//! nondeterminism family) without paying for a full corpus replay.
//!
//! Usage:
//!   OLLAMA_BASE_URL=http://192.168.1.117:11434 \
//!   RADIOBOX_VOICE_MODEL=gemma4:e4b-nvfp4 \
//!   PROBE_UTTS="What's playing?|play the news and weather." PROBE_N=5 \
//!     cargo run -p radiobox-voice --example probe_utterances
use radiobox_voice::{ollama, Input, VoiceConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let utts_raw = std::env::var("PROBE_UTTS").unwrap_or_else(|_| "What's playing?".to_string());
    let utts: Vec<&str> = utts_raw.split('|').collect();
    let n: usize = std::env::var("PROBE_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);

    let cfg = VoiceConfig::default();
    let system_prompt = radiobox_common::skill_prompts::default_intent_prompt();
    let tools = radiobox_common::skill_prompts::default_intent_tools();
    println!(
        "model={} base={} think={} n={}",
        cfg.model,
        cfg.ollama_base_url,
        ollama::AGGREGATOR_THINK,
        n
    );

    for utt in utts {
        for i in 0..n {
            let started = std::time::Instant::now();
            let result = ollama::chat(
                &Input::text(utt),
                &cfg,
                &system_prompt,
                &tools,
                ollama::AGGREGATOR_THINK,
            )
            .await;
            let ms = started.elapsed().as_millis();
            match result {
                Ok(tc) => println!(
                    "{utt:?} run {i}: {} ({ms} ms) args={}",
                    tc.name, tc.arguments
                ),
                Err(e) => println!("{utt:?} run {i}: ERR ({ms} ms) {e:#}"),
            }
        }
    }
    Ok(())
}
