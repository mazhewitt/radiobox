//! **NOTE (post `remove-voice-intent-audio-path`):** The audio-multimodal
//! call shape exercised here was removed from the production code path —
//! `radiobox_voice::ollama::chat` is now text-only. This example still
//! constructs `input_audio` JSON bodies directly and will fail against the
//! current Pi/UTM Gemma quant (`gemma4:e4b-nvfp4` has no audio modality).
//! Kept as the corpus-runner skeleton; convert to text-only (transcript
//! from manifest) before re-running. See
//! `openspec/changes/archive/2026-05-09-utility-domains-spike/report.md`.
//!
//! Spike binary — openspec/changes/utility-domains-spike, tasks §2.
//!
//! Measures audio-to-tool_call latency on the existing 50-utterance corpus
//! across three system-prompt configurations:
//!
//!   A — today's prompt unchanged (5 production tools).
//!   B — A + `set_timer` + `add_to_shopping_list` declared as tools, no new
//!       few-shot examples.
//!   C — B + two illustrative few-shot examples per new utility domain.
//!
//! Output: per-utterance `{ fixture, config, latency_ms, tool_call_ok,
//! heard_text }` rows written to
//! `crates/radiobox-voice/spike/results/prompt-growth-<host>-<date>.json`.
//!
//! NOTE on Template B vs production. design.md says "all three configurations
//! use Template B (user-said-line + audio in one user message)" from the
//! pi-asr-spike report. Production today (`crates/radiobox-voice/src/ollama.rs`)
//! sends audio-only in the user message — Template B as a research template
//! never shipped. So Config A here measures "today's tools + a transcript
//! hint", not "production today exactly". The headline regression numbers
//! `(median(B) - median(A))` and `(median(C) - median(A))` are still valid as
//! deltas because the transcript hint is held constant across configs.
//!
//! Run:
//!   cargo run --release -p radiobox-voice --example prompt_growth_smoke -- \
//!       --config A --corpus audio
//!
//! Targets: `OLLAMA_BASE_URL`, `RADIOBOX_VOICE_MODEL` env vars (per VoiceConfig
//! defaults — `127.0.0.1:11434` and `gemma4:e4b`).

use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use clap::{Parser, ValueEnum};
use radiobox_voice::types::VoiceConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Parser, Debug)]
#[command(about = "Measure audio-to-tool_call latency under different prompt configs")]
struct Args {
    /// Prompt configuration to use.
    #[arg(long, value_enum)]
    config: PromptConfig,

    /// Which corpus to run.
    #[arg(long, value_enum, default_value_t = Corpus::Audio)]
    corpus: Corpus,

    /// Number of warm runs per fixture (cold runs discarded — see --skip-cold).
    #[arg(long, default_value_t = 3)]
    runs: u32,

    /// Number of leading runs to discard (warm-up).
    #[arg(long, default_value_t = 2)]
    skip_cold: u32,

    /// Limit corpus size (debugging).
    #[arg(long)]
    limit: Option<usize>,

    /// Override output path. Default: spike/results/prompt-growth-<host>-<date>.json
    #[arg(long)]
    output: Option<PathBuf>,

    /// Print per-utterance progress.
    #[arg(long)]
    verbose: bool,
}

#[derive(Copy, Clone, Debug, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
enum PromptConfig {
    A,
    B,
    C,
}

#[derive(Copy, Clone, Debug, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
enum Corpus {
    Audio,
    Utility,
    Both,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestRoot {
    #[serde(default, rename = "entry")]
    entries: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct ManifestEntry {
    file: String,
    tool: String,
    #[serde(default)]
    entity: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    transcript: Option<String>,
    #[serde(default)]
    expect_unresolved: bool,
    #[serde(default)]
    duration_seconds: Option<u32>,
    #[serde(default)]
    item: Option<String>,
    #[serde(default)]
    domain: Option<String>,
}

#[derive(Debug, Serialize)]
struct ResultRow {
    fixture: String,
    config: PromptConfig,
    domain: &'static str,
    expected_tool: String,
    actual_tool: Option<String>,
    tool_call_ok: bool,
    heard_text: Option<String>,
    latency_ms: u128,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct OutputDoc {
    config: PromptConfig,
    corpus: Corpus,
    runs: u32,
    skip_cold: u32,
    host: String,
    model: String,
    ollama_base_url: String,
    started: String,
    rows: Vec<ResultRow>,
    summary: Summary,
}

#[derive(Debug, Serialize)]
struct Summary {
    total: usize,
    tool_call_ok: usize,
    median_ms: f64,
    p95_ms: f64,
    by_domain: serde_json::Map<String, serde_json::Value>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let cfg = VoiceConfig::default();

    let repo_root = repo_root()?;
    let entries = load_corpus(&repo_root, args.corpus)?;
    let entries = match args.limit {
        Some(n) => entries.into_iter().take(n).collect(),
        None => entries,
    };
    eprintln!(
        "Loaded {} fixtures (corpus={:?})",
        entries.len(),
        args.corpus
    );

    let system_prompt = system_prompt_for(args.config);
    let tools = tools_for(args.config);
    let started = chrono::Utc::now().to_rfc3339();

    eprintln!(
        "Config {:?} — Ollama {} model {}",
        args.config, cfg.ollama_base_url, cfg.model
    );

    // One warm-up so the model is resident before measurements start.
    if let Err(e) = warmup(&cfg).await {
        eprintln!("warmup failed (continuing anyway): {e}");
    }

    let mut rows = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let path = entry_path(&repo_root, entry);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                if args.verbose {
                    eprintln!(
                        "[{}/{}] {} — MISSING: {e}",
                        i + 1,
                        entries.len(),
                        entry.file
                    );
                }
                rows.push(ResultRow {
                    fixture: entry.file.clone(),
                    config: args.config,
                    domain: domain_of(entry),
                    expected_tool: entry.tool.clone(),
                    actual_tool: None,
                    tool_call_ok: false,
                    heard_text: None,
                    latency_ms: 0,
                    error: Some(format!("file missing: {e}")),
                });
                continue;
            }
        };

        let mut samples: Vec<u128> = Vec::new();
        let mut last_tool: Option<String> = None;
        let mut last_heard: Option<String> = None;
        let mut last_err: Option<String> = None;
        for run in 0..args.runs {
            match chat_once(
                &bytes,
                entry.transcript.as_deref(),
                system_prompt,
                &tools,
                &cfg,
            )
            .await
            {
                Ok(outcome) => {
                    samples.push(outcome.latency_ms);
                    last_tool = Some(outcome.tool_name);
                    last_heard = outcome.heard_text;
                    last_err = None;
                    if run >= args.skip_cold && args.verbose {
                        eprintln!(
                            "[{}/{}] {} run {} — {} ms",
                            i + 1,
                            entries.len(),
                            entry.file,
                            run,
                            outcome.latency_ms
                        );
                    }
                }
                Err(e) => {
                    last_err = Some(format!("{e}"));
                    if args.verbose {
                        eprintln!(
                            "[{}/{}] {} run {} — ERR {e}",
                            i + 1,
                            entries.len(),
                            entry.file,
                            run
                        );
                    }
                }
            }
        }

        let warm_samples: Vec<u128> = samples.into_iter().skip(args.skip_cold as usize).collect();
        let median = if warm_samples.is_empty() {
            0
        } else {
            let mut s = warm_samples.clone();
            s.sort();
            s[s.len() / 2]
        };

        let tool_ok = match (&last_tool, &entry.tool, entry.expect_unresolved) {
            (Some(actual), expected, false) => actual == expected,
            (None, _, true) => true, // refusal expected, no tool_call expected
            _ => false,
        };

        rows.push(ResultRow {
            fixture: entry.file.clone(),
            config: args.config,
            domain: domain_of(entry),
            expected_tool: entry.tool.clone(),
            actual_tool: last_tool,
            tool_call_ok: tool_ok,
            heard_text: last_heard,
            latency_ms: median,
            error: last_err,
        });
    }

    let summary = summarise(&rows);
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    let doc = OutputDoc {
        config: args.config,
        corpus: args.corpus,
        runs: args.runs,
        skip_cold: args.skip_cold,
        host: host.clone(),
        model: cfg.model.clone(),
        ollama_base_url: cfg.ollama_base_url.clone(),
        started,
        rows,
        summary,
    };

    let output_path = match args.output {
        Some(p) => p,
        None => default_output_path(&repo_root, args.config, &host),
    };
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let json = serde_json::to_string_pretty(&doc)?;
    std::fs::write(&output_path, json)?;
    eprintln!("Wrote {}", output_path.display());
    eprintln!(
        "Summary: median {} ms, p95 {} ms, tool_call_ok {}/{}",
        doc.summary.median_ms as u64,
        doc.summary.p95_ms as u64,
        doc.summary.tool_call_ok,
        doc.summary.total
    );

    Ok(())
}

struct ChatOutcome {
    tool_name: String,
    heard_text: Option<String>,
    latency_ms: u128,
}

async fn chat_once(
    bytes: &[u8],
    transcript_hint: Option<&str>,
    system_prompt: &str,
    tools: &Value,
    cfg: &VoiceConfig,
) -> Result<ChatOutcome> {
    let url = format!(
        "{}/v1/chat/completions",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    // Template B (per design.md): the user's said line + audio bytes in a
    // single user message. The transcript hint is held constant across
    // configs — see file header note on Template B vs production.
    let mut content_parts: Vec<Value> = Vec::new();
    if let Some(t) = transcript_hint {
        content_parts.push(json!({
            "type": "text",
            "text": format!("The user said: \"{t}\"")
        }));
    }
    content_parts.push(json!({
        "type": "input_audio",
        "input_audio": { "data": B64.encode(bytes), "format": "wav" }
    }));

    let body = json!({
        "model": cfg.model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": content_parts}
        ],
        "tools": tools,
        "tool_choice": "auto",
        "reasoning_effort": "low",
        "keep_alive": cfg.keep_alive,
        "temperature": 0.0
    });

    let started = Instant::now();
    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .with_context(|| format!("decoding response (status {status})"))?;
    let latency_ms = started.elapsed().as_millis();
    if !status.is_success() {
        return Err(anyhow!("ollama returned {status}: {body}"));
    }

    let choice = body
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| anyhow!("no choices: {body}"))?;
    let message = choice
        .get("message")
        .ok_or_else(|| anyhow!("choice has no message"))?;
    let calls = message
        .get("tool_calls")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            let prose = message
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            anyhow!("no tool_call (prose: {prose:?})")
        })?;
    let first = calls.first().ok_or_else(|| anyhow!("empty tool_calls"))?;
    let func = first
        .get("function")
        .ok_or_else(|| anyhow!("tool call missing function"))?;
    let name = func
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("tool call missing name"))?
        .to_string();
    let raw_args = func.get("arguments").cloned().unwrap_or(Value::Null);
    let args_obj: Value = match raw_args {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
        other => other,
    };
    let heard = args_obj
        .get("heard_text")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Ok(ChatOutcome {
        tool_name: name,
        heard_text: heard,
        latency_ms,
    })
}

async fn warmup(cfg: &VoiceConfig) -> Result<()> {
    let url = format!(
        "{}/v1/chat/completions",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;
    let body = json!({
        "model": cfg.model,
        "messages": [{"role": "user", "content": "ping"}],
        "keep_alive": cfg.keep_alive,
        "max_tokens": 1
    });
    let resp = client.post(&url).json(&body).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("warmup status {}", resp.status()));
    }
    Ok(())
}

fn summarise(rows: &[ResultRow]) -> Summary {
    let mut latencies: Vec<u128> = rows
        .iter()
        .filter(|r| r.error.is_none())
        .map(|r| r.latency_ms)
        .collect();
    latencies.sort();
    let median = pct(&latencies, 50.0);
    let p95 = pct(&latencies, 95.0);
    let tool_ok = rows.iter().filter(|r| r.tool_call_ok).count();

    let mut by_domain = serde_json::Map::new();
    for d in ["audio", "utility"] {
        let domain_rows: Vec<&ResultRow> = rows.iter().filter(|r| r.domain == d).collect();
        if domain_rows.is_empty() {
            continue;
        }
        let mut ls: Vec<u128> = domain_rows
            .iter()
            .filter(|r| r.error.is_none())
            .map(|r| r.latency_ms)
            .collect();
        ls.sort();
        by_domain.insert(
            d.to_string(),
            json!({
                "total": domain_rows.len(),
                "tool_call_ok": domain_rows.iter().filter(|r| r.tool_call_ok).count(),
                "median_ms": pct(&ls, 50.0),
                "p95_ms": pct(&ls, 95.0),
            }),
        );
    }

    Summary {
        total: rows.len(),
        tool_call_ok: tool_ok,
        median_ms: median,
        p95_ms: p95,
        by_domain,
    }
}

fn pct(sorted: &[u128], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((p / 100.0) * (sorted.len() as f64 - 1.0)).round() as usize;
    sorted[idx.min(sorted.len() - 1)] as f64
}

fn repo_root() -> Result<PathBuf> {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    Ok(here
        .parent()
        .ok_or_else(|| anyhow!("crates dir"))?
        .parent()
        .ok_or_else(|| anyhow!("workspace root"))?
        .to_path_buf())
}

fn load_corpus(repo_root: &Path, corpus: Corpus) -> Result<Vec<ManifestEntry>> {
    let mut out = Vec::new();
    if matches!(corpus, Corpus::Audio | Corpus::Both) {
        out.extend(load_one(&repo_root.join("sounds/manifest.toml"))?);
    }
    if matches!(corpus, Corpus::Utility | Corpus::Both) {
        out.extend(load_one(&repo_root.join("sounds/manifest-utility.toml"))?);
    }
    Ok(out)
}

fn load_one(path: &Path) -> Result<Vec<ManifestEntry>> {
    let s = std::fs::read_to_string(path)
        .with_context(|| format!("reading manifest {}", path.display()))?;
    let m: ManifestRoot = toml::from_str(&s)?;
    Ok(m.entries)
}

fn entry_path(repo_root: &Path, entry: &ManifestEntry) -> PathBuf {
    repo_root.join("sounds").join(&entry.file)
}

fn domain_of(entry: &ManifestEntry) -> &'static str {
    match entry.domain.as_deref() {
        Some("utility") => "utility",
        _ => "audio",
    }
}

fn default_output_path(repo_root: &Path, config: PromptConfig, host: &str) -> PathBuf {
    let date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let cfg_letter = match config {
        PromptConfig::A => "A",
        PromptConfig::B => "B",
        PromptConfig::C => "C",
    };
    repo_root
        .join("crates/radiobox-voice/spike/results")
        .join(format!(
            "prompt-growth-{cfg_letter}-{}-{date}.json",
            sanitize(host)
        ))
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect()
}

// ---------- Prompt configurations (the spike's whole point) ----------------

/// Config A — verbatim copy of the production system prompt as of utility-
/// domains-spike (see crates/radiobox-voice/src/lib.rs SYSTEM_PROMPT).
const SYSTEM_PROMPT_A: &str = concat!(
    "You are the intent parser for a BBC audio player. You MUST emit exactly one tool call ",
    "for any request that names a BBC station, programme, or playback command. Never refuse ",
    "such a request, even if the title sounds like a phrase or a number.\n",
    "\n",
    "Tool selection:\n",
    "- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/",
    "6 Music/1Xtra/Asian Network/World Service).\n",
    "- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. ",
    "  Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' ",
    "  or 'put on' as a literal title; do not parse them as instructions.\n",
    "- `playback_control` — for bare commands controlling current audio: stop / pause / resume / ",
    "louder / quieter / turn it up / turn it down / next / previous / skip.\n",
    "- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.\n",
    "- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'.\n",
    "\n",
    "Hard examples (these are real BBC programme titles — always treat as `play_audio`):\n",
    "- 'play More or Less' → play_audio(name='More or Less')\n",
    "- 'play PM' → play_audio(name='PM')\n",
    "- 'play In Our Time' → play_audio(name='In Our Time')\n",
    "- 'play The Food Programme' → play_audio(name='The Food Programme')\n",
    "- 'play Today' → play_audio(name='Today')\n",
    "- 'play Start the Week' → play_audio(name='Start the Week')\n",
    "\n",
    "Other rules:\n",
    "- Preserve British English spelling (programmes, colour).\n",
    "- Always populate `heard_text` with your verbatim transcription.\n",
    "- For requests clearly outside BBC audio (weather, timers, general questions), refuse in one ",
    "  short sentence and do NOT call any tool."
);

/// Config B — A's prompt minus the "refuse on timers" sentence (since timers
/// now have a tool), plus a tool-selection bullet for each new utility tool.
/// No new few-shots.
const SYSTEM_PROMPT_B: &str = concat!(
    "You are the intent parser for a BBC audio player and a small home utility assistant. ",
    "You MUST emit exactly one tool call for any request that names a BBC station, programme, ",
    "playback command, timer, or shopping-list addition. Never refuse such a request, even if ",
    "the title sounds like a phrase or a number.\n",
    "\n",
    "Tool selection:\n",
    "- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/",
    "6 Music/1Xtra/Asian Network/World Service).\n",
    "- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. ",
    "  Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' ",
    "  or 'put on' as a literal title; do not parse them as instructions.\n",
    "- `playback_control` — for bare commands controlling current audio: stop / pause / resume / ",
    "louder / quieter / turn it up / turn it down / next / previous / skip.\n",
    "- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.\n",
    "- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'.\n",
    "- `set_timer` — when the user asks to set, start, or begin a timer for a duration.\n",
    "- `add_to_shopping_list` — when the user asks to add an item to the shopping list (or just ",
    "'add X', 'put X on the list').\n",
    "\n",
    "Hard examples (these are real BBC programme titles — always treat as `play_audio`):\n",
    "- 'play More or Less' → play_audio(name='More or Less')\n",
    "- 'play PM' → play_audio(name='PM')\n",
    "- 'play In Our Time' → play_audio(name='In Our Time')\n",
    "- 'play The Food Programme' → play_audio(name='The Food Programme')\n",
    "- 'play Today' → play_audio(name='Today')\n",
    "- 'play Start the Week' → play_audio(name='Start the Week')\n",
    "\n",
    "Other rules:\n",
    "- Preserve British English spelling (programmes, colour).\n",
    "- Always populate `heard_text` with your verbatim transcription.\n",
    "- For requests outside BBC audio, timers, and shopping-list (weather, news summaries, ",
    "  general questions), refuse in one short sentence and do NOT call any tool."
);

/// Config C — B's prompt + 2 timer few-shots + 2 shopping-list few-shots.
const SYSTEM_PROMPT_C: &str = concat!(
    "You are the intent parser for a BBC audio player and a small home utility assistant. ",
    "You MUST emit exactly one tool call for any request that names a BBC station, programme, ",
    "playback command, timer, or shopping-list addition. Never refuse such a request, even if ",
    "the title sounds like a phrase or a number.\n",
    "\n",
    "Tool selection:\n",
    "- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/",
    "6 Music/1Xtra/Asian Network/World Service).\n",
    "- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. ",
    "  Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' ",
    "  or 'put on' as a literal title; do not parse them as instructions.\n",
    "- `playback_control` — for bare commands controlling current audio: stop / pause / resume / ",
    "louder / quieter / turn it up / turn it down / next / previous / skip.\n",
    "- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.\n",
    "- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'.\n",
    "- `set_timer` — when the user asks to set, start, or begin a timer for a duration.\n",
    "- `add_to_shopping_list` — when the user asks to add an item to the shopping list (or just ",
    "'add X', 'put X on the list').\n",
    "\n",
    "Hard examples (these are real BBC programme titles — always treat as `play_audio`):\n",
    "- 'play More or Less' → play_audio(name='More or Less')\n",
    "- 'play PM' → play_audio(name='PM')\n",
    "- 'play In Our Time' → play_audio(name='In Our Time')\n",
    "- 'play The Food Programme' → play_audio(name='The Food Programme')\n",
    "- 'play Today' → play_audio(name='Today')\n",
    "- 'play Start the Week' → play_audio(name='Start the Week')\n",
    "\n",
    "Timer examples:\n",
    "- 'set a timer for 10 minutes' → set_timer(duration_seconds=600)\n",
    "- 'start a 90-second timer' → set_timer(duration_seconds=90)\n",
    "\n",
    "Shopping-list examples:\n",
    "- 'add olive oil to the shopping list' → add_to_shopping_list(item='olive oil')\n",
    "- 'put bread on the list' → add_to_shopping_list(item='bread')\n",
    "\n",
    "Other rules:\n",
    "- Preserve British English spelling (programmes, colour).\n",
    "- Always populate `heard_text` with your verbatim transcription.\n",
    "- For requests outside BBC audio, timers, and shopping-list (weather, news summaries, ",
    "  general questions), refuse in one short sentence and do NOT call any tool."
);

fn system_prompt_for(c: PromptConfig) -> &'static str {
    match c {
        PromptConfig::A => SYSTEM_PROMPT_A,
        PromptConfig::B => SYSTEM_PROMPT_B,
        PromptConfig::C => SYSTEM_PROMPT_C,
    }
}

fn tools_for(c: PromptConfig) -> Value {
    let mut tools = production_tools();
    if matches!(c, PromptConfig::B | PromptConfig::C) {
        tools.push(set_timer_schema());
        tools.push(add_to_shopping_list_schema());
    }
    Value::Array(tools)
}

/// Verbatim copy of crates/radiobox-common/src/tool_schemas.rs::tool_definitions().
/// Held inline here so the spike does not import any production tool registry.
fn production_tools() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "play_live_radio",
                "description": "Start playing a live BBC radio station such as Radio 1, 2, 3, 4, 4 Extra, 5 Live, 6 Music, BBC World Service, or BBC Asian Network.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "station": {"type": "string", "description": "Human-readable station name as the user said it."},
                        "heard_text": {"type": "string", "description": "Your verbatim transcription of the user's utterance."}
                    },
                    "required": ["station", "heard_text"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "play_audio",
                "description": "Play any named BBC radio series, podcast, or on-demand programme the user asks for by name.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "description": "The name of the show, series, or episode as the user said it."},
                        "heard_text": {"type": "string", "description": "Your verbatim transcription of the user's utterance."}
                    },
                    "required": ["name", "heard_text"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "search_bbc_sounds",
                "description": "Search the BBC Sounds catalogue for programmes matching a free-text query.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "description": "Free-text search query."},
                        "heard_text": {"type": "string", "description": "Your verbatim transcription of the user's utterance."}
                    },
                    "required": ["query", "heard_text"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "playback_control",
                "description": "Only for literal playback commands controlling audio already playing.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": {"type": "string", "enum": ["pause", "resume", "stop"], "description": "The control to apply."},
                        "heard_text": {"type": "string", "description": "Your verbatim transcription of the user's utterance."}
                    },
                    "required": ["action", "heard_text"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "now_playing",
                "description": "Report what is currently playing.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "heard_text": {"type": "string", "description": "Your verbatim transcription of the user's utterance."}
                    },
                    "required": ["heard_text"]
                }
            }
        }),
    ]
}

fn set_timer_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "set_timer",
            "description": "Start a countdown timer for the duration the user asked for. Convert phrases like 'ten minutes', '90 seconds', 'an hour and a half', 'two and a half minutes' into total seconds.",
            "parameters": {
                "type": "object",
                "properties": {
                    "duration_seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Total duration in seconds."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["duration_seconds", "heard_text"]
            }
        }
    })
}

fn add_to_shopping_list_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "add_to_shopping_list",
            "description": "Add an item to the user's shopping list. Strip courtesy prefixes ('could you', 'please') and trailing 'to the (shopping) list' from the captured item; preserve the item name as the user said it otherwise.",
            "parameters": {
                "type": "object",
                "properties": {
                    "item": {
                        "type": "string",
                        "description": "The item name as the user said it (e.g. 'olive oil', 'spaghetti and tomatoes')."
                    },
                    "heard_text": {
                        "type": "string",
                        "description": "Your verbatim transcription of the user's utterance."
                    }
                },
                "required": ["item", "heard_text"]
            }
        }
    })
}
