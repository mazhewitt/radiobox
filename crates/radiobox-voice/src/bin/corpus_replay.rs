//! Nightly corpus replay on the Mac Studio
//! (.scratch/corpus-replay-per-quant-ci-gating unit 2).
//!
//! Replays the embedded baseline against the live Ollama
//! (`OLLAMA_BASE_URL`, `RADIOBOX_VOICE_MODEL`) and pushes ONE line to Loki:
//! `{job="corpus-replay"} drifted=<N> env_changed=<bool> ollama=<ver> digest=<short>`.
//! The Grafana rule `corpus-replay-drift.yml` alerts on `drifted > 0` and on
//! no line for 36 h; `env_changed` alone never alerts (decision 2026-11-14).
//!
//! Usage: `corpus-replay --loki-url http://192.168.1.9:3100`
//! A row that errors counts as drifted. If the Ollama stamp cannot be read
//! nothing is pushed and the exit code is 1 (the 36 h absence rule covers it).

use radiobox_voice::corpus_replay::{
    embedded_fixture, push_line, push_to_loki, route, Drift,
};
use radiobox_voice::results::live_stamp;
use radiobox_voice::{ollama, VoiceConfig};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let loki_url = match args.iter().position(|a| a == "--loki-url") {
        Some(i) if i + 1 < args.len() => args[i + 1].clone(),
        _ => {
            eprintln!("usage: corpus-replay --loki-url <url>");
            std::process::exit(2);
        }
    };

    let fixture = embedded_fixture();
    let cfg = VoiceConfig::default();
    let live = match live_stamp(&cfg.ollama_base_url, &cfg.model, Duration::from_secs(10)).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("corpus-replay: reading live Ollama stamp: {e}");
            std::process::exit(1);
        }
    };
    let prompt = radiobox_common::skill_prompts::default_intent_prompt();
    let tools = radiobox_common::skill_prompts::default_intent_tools();
    let _ = ollama::warmup(&cfg).await;

    let mut drifted: Vec<Drift> = Vec::new();
    for row in &fixture.rows {
        let got = route(&row.utt, &cfg, &prompt, &tools)
            .await
            .unwrap_or_else(|e| format!("(error: {e})"));
        if got != row.expected_tool {
            drifted.push((row.utt.clone(), row.expected_tool.clone(), got));
        }
    }
    for (u, exp, got) in &drifted {
        eprintln!("drift: {u:?} expected {exp} got {got}");
    }

    let line = push_line(drifted.len(), fixture.meta.stamp != live, &live);
    println!("{line}");
    let ts_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    if let Err(e) = push_to_loki(&loki_url, &line, ts_ns, Duration::from_secs(10)).await {
        eprintln!("corpus-replay: {e}");
        std::process::exit(1);
    }
}
