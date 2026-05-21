//! **NOTE (post `remove-voice-intent-audio-path`):** The audio-multimodal
//! Ollama branch raced here exercised a code path that no longer exists in
//! the production orchestrator (voice intent is text-only post-ASR). The
//! spike is preserved for the parallel-router exit ramp documented in the
//! archived spike report; do not treat its Gemma branch as a current
//! measurement of voice latency.
//!
//! Spike binary — openspec/changes/utility-domains-spike, tasks §4.
//!
//! Races two branches in parallel against a captured WAV:
//!
//!   1. Moonshine Base (shells out to `python -m useful_moonshine_onnx ...`)
//!      -> regex grammar -> Option<ToolCall>.
//!   2. Ollama gemma4:e4b chat-completion (Template B prompt, current
//!      voice.intent shape) -> ToolCall.
//!
//! Logs winner, both timings, and the loser's eventual fate (Ollama HTTP
//! cancellation likely doesn't abort inference server-side — that cost is
//! recorded honestly).
//!
//! Run a single WAV:
//!   cargo run --release -p router-race -- --wav ../../../sounds/play-radio-4.wav
//!
//! Run a manifest:
//!   cargo run --release -p router-race -- --manifest ../../../sounds/manifest.toml
//!   cargo run --release -p router-race -- --manifest ../../../sounds/manifest-utility.toml
//!
//! Targets `OLLAMA_BASE_URL` (default `http://localhost:11434`) and
//! `RADIOBOX_VOICE_MODEL` (default `gemma4:e4b`). Moonshine paths are passed
//! via `--moonshine-cli` (default: `python3 -m useful_moonshine_onnx`).

use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use clap::Parser;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::process::Command;

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Parser, Debug)]
#[command(about = "Race a Moonshine+regex branch against Gemma for utility-domains-spike")]
struct Args {
    /// Single WAV to race.
    #[arg(long, group = "input")]
    wav: Option<PathBuf>,

    /// Manifest of WAVs to race (sounds/manifest.toml or manifest-utility.toml).
    #[arg(long, group = "input")]
    manifest: Option<PathBuf>,

    /// Output JSON (default: spike/results/race-<host>-<date>.json).
    #[arg(long)]
    output: Option<PathBuf>,

    /// CLI to invoke for Moonshine Base. Must accept `--wav <path>` and
    /// print the transcription to stdout (one line, no extra prose).
    /// Defaults to a small wrapper around the upstream useful_moonshine_onnx
    /// package — see README.md.
    #[arg(long, default_value = "python3")]
    moonshine_cli: String,

    /// Args to pass before `<wav>` (template + script invocation).
    /// Defaults assume `python3 -m useful_moonshine_onnx <wav>`.
    #[arg(long, num_args=0.., default_values_t=vec!["-m".to_string(), "useful_moonshine_onnx".to_string()])]
    moonshine_args: Vec<String>,

    /// Ollama base URL.
    #[arg(long, default_value = "http://localhost:11434")]
    ollama_url: String,

    /// Ollama model.
    #[arg(long, default_value = "gemma4:e4b")]
    model: String,

    /// Print per-fixture progress.
    #[arg(long)]
    verbose: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if args.wav.is_none() && args.manifest.is_none() {
        return Err(anyhow!("pass --wav <path> or --manifest <path>"));
    }

    let started = chrono::Utc::now().to_rfc3339();
    let mut rows: Vec<RaceRow> = Vec::new();

    if let Some(p) = &args.wav {
        let row = race_one(p, &args).await;
        if args.verbose {
            eprintln!("{}", summarise_row(&row));
        }
        rows.push(row);
    }

    if let Some(m) = &args.manifest {
        let entries = load_manifest(m)?;
        let base = m.parent().unwrap_or(Path::new(""));
        for (i, entry) in entries.iter().enumerate() {
            let path = base.join(&entry.file);
            if !path.exists() {
                if args.verbose {
                    eprintln!("[{}/{}] {} — MISSING", i + 1, entries.len(), entry.file);
                }
                rows.push(RaceRow {
                    fixture: entry.file.clone(),
                    expected_tool: Some(entry.tool.clone()),
                    domain: domain_of(entry),
                    moonshine_transcript: None,
                    moonshine_grammar_match: None,
                    moonshine_ms: None,
                    moonshine_correct: None,
                    gemma_tool: None,
                    gemma_args: None,
                    gemma_ms: None,
                    gemma_correct: None,
                    winner: "skipped",
                    notes: vec!["fixture file missing".into()],
                });
                continue;
            }
            let mut row = race_one(&path, &args).await;
            row.fixture = entry.file.clone();
            row.expected_tool = Some(entry.tool.clone());
            row.domain = domain_of(entry);
            row.moonshine_correct = match (&row.moonshine_grammar_match, &row.expected_tool) {
                (Some(m), Some(exp)) => Some(m.tool_name == *exp),
                _ => None,
            };
            row.gemma_correct = match (&row.gemma_tool, &row.expected_tool) {
                (Some(t), Some(exp)) => Some(t == exp),
                _ => None,
            };
            if args.verbose {
                eprintln!("[{}/{}] {}", i + 1, entries.len(), summarise_row(&row));
            }
            rows.push(row);
        }
    }

    let summary = summarise(&rows);
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    let doc = OutputDoc {
        host: host.clone(),
        model: args.model.clone(),
        ollama_url: args.ollama_url.clone(),
        moonshine_cli: format!("{} {}", args.moonshine_cli, args.moonshine_args.join(" ")),
        started,
        rows,
        summary,
    };
    let output_path = match args.output {
        Some(p) => p,
        None => {
            let date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
            let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            here.parent()
                .and_then(|p| p.parent())
                .map(|p| p.join("spike/results"))
                .unwrap_or_else(|| PathBuf::from("spike/results"))
                .join(format!("race-{}-{date}.json", sanitize(&host)))
        }
    };
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(&output_path, serde_json::to_string_pretty(&doc)?)?;
    eprintln!("Wrote {}", output_path.display());
    Ok(())
}

// ---------------------------------------------------------------------------
// Race
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Default)]
struct RaceRow {
    fixture: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_tool: Option<String>,
    domain: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    moonshine_transcript: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    moonshine_grammar_match: Option<GrammarMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    moonshine_ms: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    moonshine_correct: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gemma_tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gemma_args: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gemma_ms: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gemma_correct: Option<bool>,
    /// "moonshine" | "gemma" | "tie" | "neither" | "skipped"
    winner: &'static str,
    notes: Vec<String>,
}

async fn race_one(wav: &Path, args: &Args) -> RaceRow {
    let bytes = match std::fs::read(wav) {
        Ok(b) => b,
        Err(e) => {
            return RaceRow {
                fixture: wav.display().to_string(),
                winner: "skipped",
                notes: vec![format!("read failed: {e}")],
                ..Default::default()
            };
        }
    };

    // Fire both branches in parallel and capture both results plus their
    // timings — we don't actually use tokio::select! to "drop" the loser
    // because we want both timings recorded for the report. The "winner" is
    // computed post-hoc from time-to-tool_call. The cancellation cost
    // (Ollama keeps generating server-side) is the same either way; we note
    // it in the report.
    let m_handle = tokio::spawn(run_moonshine(
        wav.to_path_buf(),
        args.moonshine_cli.clone(),
        args.moonshine_args.clone(),
    ));
    let g_handle = tokio::spawn(run_gemma(
        bytes,
        args.ollama_url.clone(),
        args.model.clone(),
    ));

    let m_result = m_handle.await.unwrap_or_else(|e| Err(anyhow!("join: {e}")));
    let g_result = g_handle.await.unwrap_or_else(|e| Err(anyhow!("join: {e}")));

    let mut row = RaceRow {
        fixture: wav.display().to_string(),
        winner: "neither",
        ..Default::default()
    };

    let mut m_ok_ms: Option<u128> = None;
    match m_result {
        Ok(m) => {
            row.moonshine_transcript = Some(m.transcript.clone());
            row.moonshine_ms = Some(m.elapsed_ms);
            let g = grammar_match(&m.transcript);
            if g.is_some() {
                m_ok_ms = Some(m.elapsed_ms);
            }
            row.moonshine_grammar_match = g;
        }
        Err(e) => row.notes.push(format!("moonshine error: {e}")),
    }

    let mut g_ok_ms: Option<u128> = None;
    match g_result {
        Ok(g) => {
            row.gemma_tool = Some(g.tool_name.clone());
            row.gemma_args = Some(g.args);
            row.gemma_ms = Some(g.elapsed_ms);
            g_ok_ms = Some(g.elapsed_ms);
        }
        Err(e) => row.notes.push(format!("gemma error: {e}")),
    }

    row.winner = match (m_ok_ms, g_ok_ms) {
        (Some(m), Some(g)) if m < g => "moonshine",
        (Some(m), Some(g)) if g < m => "gemma",
        (Some(_), Some(_)) => "tie",
        (Some(_), None) => "moonshine",
        (None, Some(_)) => "gemma",
        (None, None) => "neither",
    };

    row
}

// ---------------------------------------------------------------------------
// Branch 1: Moonshine Base + regex grammar
// ---------------------------------------------------------------------------

struct MoonshineOutcome {
    transcript: String,
    elapsed_ms: u128,
}

async fn run_moonshine(
    wav: PathBuf,
    cli: String,
    cli_args: Vec<String>,
) -> Result<MoonshineOutcome> {
    let started = Instant::now();
    let mut full_args: Vec<String> = cli_args;
    full_args.push(wav.display().to_string());
    let output = Command::new(&cli)
        .args(&full_args)
        .output()
        .await
        .with_context(|| format!("running {cli} {}", full_args.join(" ")))?;
    let elapsed_ms = started.elapsed().as_millis();
    if !output.status.success() {
        return Err(anyhow!(
            "moonshine cli exit {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    // Take the last non-empty line of stdout; some wrappers print logs above.
    let stdout = String::from_utf8_lossy(&output.stdout);
    let transcript = stdout
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .last()
        .unwrap_or("")
        .to_string();
    Ok(MoonshineOutcome {
        transcript,
        elapsed_ms,
    })
}

#[derive(Debug, Clone, Serialize)]
struct GrammarMatch {
    tool_name: String,
    args: Value,
    matched_pattern: &'static str,
}

/// Whole-utterance grammar over the Moonshine transcript. Returns Some when
/// any pattern matches with high confidence; None means "fall through to the
/// Gemma path." Patterns mirror design.md § Parallel race binary.
fn grammar_match(raw: &str) -> Option<GrammarMatch> {
    let t = normalise(raw);

    // Live stations — phonetic alternatives per pi-asr-spike findings
    // (Radio 4 → "for", Radio 2 → "too", Radio 5 → "five", "1xtra"/"one extra").
    if let Some(station) = match_station(&t) {
        return Some(GrammarMatch {
            tool_name: "play_live_radio".into(),
            args: json!({"station": station, "heard_text": raw.trim()}),
            matched_pattern: "live_station",
        });
    }

    // Playback verbs — bare-word forms.
    if let Some(action) = match_playback(&t) {
        return Some(GrammarMatch {
            tool_name: "playback_control".into(),
            args: json!({"action": action, "heard_text": raw.trim()}),
            matched_pattern: "playback_control",
        });
    }

    // Now playing.
    let nowplaying =
        Regex::new(r"^(?:hey jarvis,? )?(?:what'?s (?:playing|on)|what am i listening to)\b")
            .unwrap();
    if nowplaying.is_match(&t) {
        return Some(GrammarMatch {
            tool_name: "now_playing".into(),
            args: json!({"heard_text": raw.trim()}),
            matched_pattern: "now_playing",
        });
    }

    // Timer.
    if let Some(secs) = match_timer(&t) {
        return Some(GrammarMatch {
            tool_name: "set_timer".into(),
            args: json!({"duration_seconds": secs, "heard_text": raw.trim()}),
            matched_pattern: "set_timer",
        });
    }

    // Shopping.
    if let Some(item) = match_shopping(&t) {
        return Some(GrammarMatch {
            tool_name: "add_to_shopping_list".into(),
            args: json!({"item": item, "heard_text": raw.trim()}),
            matched_pattern: "add_to_shopping_list",
        });
    }

    None
}

fn normalise(s: &str) -> String {
    s.to_lowercase()
        .replace(['\'', '"', '.', ',', '!', '?'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn match_station(t: &str) -> Option<&'static str> {
    let stations: &[(Regex, &str)] = &STATIONS;
    for (re, id) in stations.iter() {
        if re.is_match(t) {
            return Some(*id);
        }
    }
    None
}

// Compile lazily.
use std::sync::LazyLock;
static STATIONS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    // Each pattern matches a whole-utterance command. Phonetic alternatives
    // come from pi-asr-spike findings:
    //   Radio 4 → "for"/"four"/"4"
    //   Radio 2 → "too"/"two"/"2"
    //   1Xtra   → "1xtra"/"one extra"/"1 extra"
    let p = |pat: &str, id: &'static str| (Regex::new(pat).unwrap(), id);
    let prefix = r"(?:hey jarvis,? )?(?:please )?(?:can you |could you |would you )?(?:put on |stick on |listen to |play |i want to listen to |put |start )?";
    vec![
        p(
            &format!(r"^(?:bbc )?radio (?:1xtra|one extra|1 extra)\b{}", trail()),
            "bbc_1xtra",
        ),
        p(
            &format!(
                r"^{prefix}(?:bbc )?(?:radio )?(?:1xtra|one extra|1 extra)\b{}",
                trail()
            ),
            "bbc_1xtra",
        ),
        p(
            &format!(
                r"^{prefix}(?:bbc )?radio (?:4 ?extra|four extra)\b{}",
                trail()
            ),
            "bbc_radio_four_extra",
        ),
        p(
            &format!(r"^{prefix}(?:bbc )?radio (?:1|one)\b{}", trail()),
            "bbc_radio_one",
        ),
        p(
            &format!(r"^{prefix}(?:bbc )?radio (?:2|two|too)\b{}", trail()),
            "bbc_radio_two",
        ),
        p(
            &format!(r"^{prefix}(?:bbc )?radio (?:3|three)\b{}", trail()),
            "bbc_radio_three",
        ),
        p(
            &format!(r"^{prefix}(?:bbc )?radio (?:4|four|for)\b{}", trail()),
            "bbc_radio_fourfm",
        ),
        p(
            &format!(
                r"^{prefix}(?:bbc )?(?:radio )?(?:5|five) live(?: sports extra)?\b{}",
                trail()
            ),
            "bbc_radio_five_live",
        ),
        p(
            &format!(
                r"^{prefix}(?:bbc )?(?:radio )?(?:6|six) ?music\b{}",
                trail()
            ),
            "bbc_6music",
        ),
        p(
            &format!(r"^{prefix}(?:bbc )?(?:the )?world service\b{}", trail()),
            "bbc_world_service",
        ),
        p(
            &format!(r"^{prefix}(?:bbc )?(?:the )?asian network\b{}", trail()),
            "bbc_asian_network",
        ),
    ]
});

fn trail() -> &'static str {
    // Allow trailing politeness ("please") but no further content words —
    // prevents "play 6 music album" from matching the 6 Music station.
    r"(?: please)?$"
}

fn match_playback(t: &str) -> Option<&'static str> {
    static RES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
        let p = |pat: &str, action: &'static str| (Regex::new(pat).unwrap(), action);
        let prefix = r"^(?:hey jarvis,? )?";
        vec![
            p(&format!(r"{prefix}stop( it)?$"), "stop"),
            p(&format!(r"{prefix}pause$"), "pause"),
            p(&format!(r"{prefix}resume$"), "resume"),
            p(
                &format!(r"{prefix}(?:louder|turn it up|volume up)$"),
                "volume_up",
            ),
            p(
                &format!(r"{prefix}(?:quieter|quiet[ae]r|softer|turn it down|volume down)$"),
                "volume_down",
            ),
            p(&format!(r"{prefix}(?:next|skip)$"), "next"),
            p(&format!(r"{prefix}(?:previous|back|prev)$"), "previous"),
        ]
    });
    for (re, action) in RES.iter() {
        if re.is_match(t) {
            return Some(*action);
        }
    }
    None
}

fn match_timer(t: &str) -> Option<u32> {
    // Capture: (verb) (timer)? for? (number) (unit)
    // Number is a digit run or a word number 1..60. Unit is second(s)/minute(s)/hour(s).
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:hey jarvis,? )?(?:please )?(?:can you |could you )?(?:set|start|begin|put on)(?: a| the)? timer(?: for)?\s+(.+)$",
        )
        .unwrap()
    });
    let caps = RE.captures(t)?;
    let tail = caps.get(1)?.as_str().trim();
    parse_duration(tail)
}

fn parse_duration(s: &str) -> Option<u32> {
    // Accept patterns like "10 minutes", "1 hour", "two and a half minutes",
    // "90 seconds", "an hour and 30 minutes".
    let s = s.trim().trim_end_matches(' ').trim_end_matches('.');
    // Split into chunks, sum up.
    let unit_re =
        Regex::new(r"(\d+(?:\.\d+)?|[a-z][a-z\s\-]*?)\s+(seconds?|minutes?|mins?|hours?|hrs?)")
            .unwrap();
    let mut total: f64 = 0.0;
    let mut matched = false;
    for caps in unit_re.captures_iter(s) {
        let raw = caps.get(1)?.as_str().trim();
        let unit = caps.get(2)?.as_str();
        let n = parse_word_number(raw)?;
        let mult = match unit {
            u if u.starts_with("sec") => 1.0,
            u if u.starts_with("min") => 60.0,
            u if u.starts_with("hour") || u.starts_with("hr") => 3600.0,
            _ => return None,
        };
        total += n * mult;
        matched = true;
    }
    if !matched {
        return None;
    }
    if total < 1.0 {
        return None;
    }
    Some(total.round() as u32)
}

fn parse_word_number(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<f64>() {
        return Some(n);
    }
    // Word numbers 1..60, plus a few fractional/article forms. Multi-word
    // entries ("a half", "an half") MUST be tried before splitting so that
    // "a half" doesn't fall through to "a" + "half" = 1.5.
    let words: &[(&str, f64)] = &[
        ("a half", 0.5),
        ("an half", 0.5),
        ("half", 0.5),
        ("an", 1.0),
        ("a", 1.0),
        ("zero", 0.0),
        ("one", 1.0),
        ("two", 2.0),
        ("three", 3.0),
        ("four", 4.0),
        ("five", 5.0),
        ("six", 6.0),
        ("seven", 7.0),
        ("eight", 8.0),
        ("nine", 9.0),
        ("ten", 10.0),
        ("eleven", 11.0),
        ("twelve", 12.0),
        ("thirteen", 13.0),
        ("fourteen", 14.0),
        ("fifteen", 15.0),
        ("sixteen", 16.0),
        ("seventeen", 17.0),
        ("eighteen", 18.0),
        ("nineteen", 19.0),
        ("twenty", 20.0),
        ("thirty", 30.0),
        ("forty", 40.0),
        ("fifty", 50.0),
        ("sixty", 60.0),
    ];
    // Multi-word lookup first ("a half" → 0.5, not "a" + "half" → 1.5).
    if let Some(n) = lookup_word_number(s, words) {
        return Some(n);
    }
    // Handle "two and a half".
    if let Some((base, rest)) = s.split_once(" and ") {
        let b = parse_word_number(base.trim())?;
        let r = parse_word_number(rest.trim())?;
        return Some(b + r);
    }
    // Handle "twenty one" style compounds.
    if let Some((tens, ones)) = s.split_once(' ') {
        if let (Some(a), Some(b)) = (
            lookup_word_number(tens, words),
            lookup_word_number(ones, words),
        ) {
            return Some(a + b);
        }
    }
    None
}

fn lookup_word_number(s: &str, table: &[(&str, f64)]) -> Option<f64> {
    table.iter().find(|(w, _)| *w == s).map(|(_, n)| *n)
}

fn match_shopping(t: &str) -> Option<String> {
    // (politeness)? (add|put) <item> (to (the) (shopping) list)?
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:hey jarvis,? )?(?:please |could you |would you )?(?:add|put)\s+(.+?)(?:\s+(?:to|on)(?:\s+the)?(?:\s+shopping)?\s+list)?$",
        )
        .unwrap()
    });
    let caps = RE.captures(t)?;
    let item = caps.get(1)?.as_str().trim();
    if item.is_empty() {
        return None;
    }
    Some(item.to_string())
}

// ---------------------------------------------------------------------------
// Branch 2: Ollama Gemma chat-completion (Template B)
// ---------------------------------------------------------------------------

struct GemmaOutcome {
    tool_name: String,
    args: Value,
    elapsed_ms: u128,
}

async fn run_gemma(bytes: Vec<u8>, base_url: String, model: String) -> Result<GemmaOutcome> {
    let url = format!("{}/v1/chat/completions", base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;

    // Production-shape system prompt + tools (verbatim from current voice.intent).
    // The race is measuring "is the parallel STT path faster than what we ship
    // today?" — so we use today's prompt, not the spike's grown prompt.
    let body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": include_str!("system_prompt.txt")},
            {"role": "user", "content": [{
                "type": "input_audio",
                "input_audio": { "data": B64.encode(&bytes), "format": "wav" }
            }]}
        ],
        "tools": production_tools(),
        "tool_choice": "auto",
        "reasoning_effort": "low",
        "keep_alive": "24h",
        "temperature": 0.0
    });

    let started = Instant::now();
    let resp = client.post(&url).json(&body).send().await?;
    let status = resp.status();
    let body: Value = resp.json().await?;
    let elapsed_ms = started.elapsed().as_millis();
    if !status.is_success() {
        return Err(anyhow!("ollama {status}: {body}"));
    }
    let choice = body
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| anyhow!("no choices"))?;
    let calls = choice
        .get("message")
        .and_then(|m| m.get("tool_calls"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("no tool_calls"))?;
    let first = calls.first().ok_or_else(|| anyhow!("empty tool_calls"))?;
    let func = first
        .get("function")
        .ok_or_else(|| anyhow!("no function"))?;
    let name = func
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("no name"))?
        .to_string();
    let raw_args = func.get("arguments").cloned().unwrap_or(Value::Null);
    let args_v: Value = match raw_args {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
        other => other,
    };
    Ok(GemmaOutcome {
        tool_name: name,
        args: args_v,
        elapsed_ms,
    })
}

fn production_tools() -> Vec<Value> {
    // Verbatim copy of crates/radiobox-common/src/tool_schemas.rs::tool_definitions().
    vec![
        json!({"type":"function","function":{"name":"play_live_radio","description":"Start playing a live BBC radio station such as Radio 1, 2, 3, 4, 4 Extra, 5 Live, 6 Music, BBC World Service, or BBC Asian Network.","parameters":{"type":"object","properties":{"station":{"type":"string"},"heard_text":{"type":"string"}},"required":["station","heard_text"]}}}),
        json!({"type":"function","function":{"name":"play_audio","description":"Play any named BBC radio series, podcast, or on-demand programme the user asks for by name.","parameters":{"type":"object","properties":{"name":{"type":"string"},"heard_text":{"type":"string"}},"required":["name","heard_text"]}}}),
        json!({"type":"function","function":{"name":"search_bbc_sounds","description":"Search the BBC Sounds catalogue for programmes matching a free-text query.","parameters":{"type":"object","properties":{"query":{"type":"string"},"heard_text":{"type":"string"}},"required":["query","heard_text"]}}}),
        json!({"type":"function","function":{"name":"playback_control","description":"Only for literal playback commands controlling audio already playing.","parameters":{"type":"object","properties":{"action":{"type":"string","enum":["pause","resume","stop"]},"heard_text":{"type":"string"}},"required":["action","heard_text"]}}}),
        json!({"type":"function","function":{"name":"now_playing","description":"Report what is currently playing.","parameters":{"type":"object","properties":{"heard_text":{"type":"string"}},"required":["heard_text"]}}}),
    ]
}

// ---------------------------------------------------------------------------
// Manifest + summary
// ---------------------------------------------------------------------------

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
    transcript: Option<String>,
    #[serde(default)]
    domain: Option<String>,
}

fn load_manifest(path: &Path) -> Result<Vec<ManifestEntry>> {
    let s = std::fs::read_to_string(path)?;
    let m: ManifestRoot = toml::from_str(&s)?;
    Ok(m.entries)
}

fn domain_of(entry: &ManifestEntry) -> &'static str {
    match entry.domain.as_deref() {
        Some("utility") => "utility",
        _ => "audio",
    }
}

#[derive(Debug, Serialize)]
struct OutputDoc {
    host: String,
    model: String,
    ollama_url: String,
    moonshine_cli: String,
    started: String,
    rows: Vec<RaceRow>,
    summary: SummaryOut,
}

#[derive(Debug, Serialize)]
struct SummaryOut {
    total: usize,
    moonshine_won: usize,
    gemma_won: usize,
    tied_or_neither: usize,
    moonshine_correct: usize,
    gemma_correct: usize,
    closed_set_router_savings_ms: f64,
    audio_long_tail_overhead_ms: f64,
}

fn summarise(rows: &[RaceRow]) -> SummaryOut {
    let mut moonshine_won = 0usize;
    let mut gemma_won = 0usize;
    let mut tied = 0usize;
    let mut m_correct = 0usize;
    let mut g_correct = 0usize;
    let mut closed_set_savings: Vec<i128> = Vec::new();
    let mut long_tail_overhead: Vec<u128> = Vec::new();
    for r in rows {
        match r.winner {
            "moonshine" => moonshine_won += 1,
            "gemma" => gemma_won += 1,
            _ => tied += 1,
        }
        if r.moonshine_correct == Some(true) {
            m_correct += 1;
        }
        if r.gemma_correct == Some(true) {
            g_correct += 1;
        }
        // closed_set: Moonshine grammar matched AND was correct
        if r.moonshine_correct == Some(true) {
            if let (Some(m), Some(g)) = (r.moonshine_ms, r.gemma_ms) {
                closed_set_savings.push(g as i128 - m as i128);
            }
        }
        // long-tail: Moonshine grammar missed but Gemma was correct
        if r.moonshine_grammar_match.is_none() && r.gemma_correct == Some(true) {
            if let Some(m) = r.moonshine_ms {
                long_tail_overhead.push(m);
            }
        }
    }
    let m_savings = median_i(&closed_set_savings);
    let lt_overhead = median_u(&long_tail_overhead);
    SummaryOut {
        total: rows.len(),
        moonshine_won,
        gemma_won,
        tied_or_neither: tied,
        moonshine_correct: m_correct,
        gemma_correct: g_correct,
        closed_set_router_savings_ms: m_savings,
        audio_long_tail_overhead_ms: lt_overhead,
    }
}

fn median_i(v: &[i128]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort();
    s[s.len() / 2] as f64
}

fn median_u(v: &[u128]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort();
    s[s.len() / 2] as f64
}

fn summarise_row(r: &RaceRow) -> String {
    format!(
        "{:<40} winner={} moonshine={:?}ms grammar={} gemma={:?}ms tool={:?}",
        r.fixture,
        r.winner,
        r.moonshine_ms,
        r.moonshine_grammar_match
            .as_ref()
            .map(|g| g.matched_pattern)
            .unwrap_or("miss"),
        r.gemma_ms,
        r.gemma_tool,
    )
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_station_play_radio_4() {
        let m = grammar_match("Play Radio 4").unwrap();
        assert_eq!(m.tool_name, "play_live_radio");
        assert_eq!(m.args["station"], "bbc_radio_fourfm");
    }

    #[test]
    fn live_station_phonetic_for() {
        // pi-asr-spike found Moonshine emits "for" instead of "4".
        let m = grammar_match("Play Radio for").unwrap();
        assert_eq!(m.args["station"], "bbc_radio_fourfm");
    }

    #[test]
    fn live_station_one_extra() {
        let m = grammar_match("Play one extra").unwrap();
        assert_eq!(m.args["station"], "bbc_1xtra");
    }

    #[test]
    fn six_music_album_does_not_false_match() {
        // Near-miss case from manifest.toml — must NOT match the 6 Music station.
        assert!(grammar_match("Play 6 music album").is_none());
    }

    #[test]
    fn playback_resume() {
        let m = grammar_match("Resume").unwrap();
        assert_eq!(m.tool_name, "playback_control");
        assert_eq!(m.args["action"], "resume");
    }

    #[test]
    fn playback_quieter() {
        let m = grammar_match("Quieter").unwrap();
        assert_eq!(m.args["action"], "volume_down");
    }

    #[test]
    fn timer_minutes() {
        let m = grammar_match("Set a timer for 10 minutes").unwrap();
        assert_eq!(m.tool_name, "set_timer");
        assert_eq!(m.args["duration_seconds"], 600);
    }

    #[test]
    fn timer_hour() {
        let m = grammar_match("Set a timer for 1 hour").unwrap();
        assert_eq!(m.args["duration_seconds"], 3600);
    }

    #[test]
    fn timer_two_and_a_half_minutes() {
        let m = grammar_match("Set a timer for two and a half minutes").unwrap();
        assert_eq!(m.args["duration_seconds"], 150);
    }

    #[test]
    fn shopping_simple() {
        let m = grammar_match("Add spaghetti to the shopping list").unwrap();
        assert_eq!(m.tool_name, "add_to_shopping_list");
        assert_eq!(m.args["item"], "spaghetti");
    }

    #[test]
    fn shopping_multi_word() {
        let m = grammar_match("Add olive oil to the shopping list").unwrap();
        assert_eq!(m.args["item"], "olive oil");
    }

    #[test]
    fn shopping_courtesy_prefix() {
        let m = grammar_match("Could you add bread to the shopping list").unwrap();
        assert_eq!(m.args["item"], "bread");
    }

    #[test]
    fn shopping_conjunction_kept_as_one_string() {
        // Open question in design.md — the grammar captures the whole tail
        // and lets the report decide whether one item or two is correct.
        let m = grammar_match("Add spaghetti and tomatoes to the shopping list").unwrap();
        assert_eq!(m.args["item"], "spaghetti and tomatoes");
    }

    #[test]
    fn now_playing() {
        let m = grammar_match("What's playing").unwrap();
        assert_eq!(m.tool_name, "now_playing");
    }

    #[test]
    fn out_of_grammar_returns_none() {
        // Programme name — Moonshine transcribes fine but the grammar can't
        // route to a tool. Falls through to Gemma.
        assert!(grammar_match("Play Desert Island Discs").is_none());
        assert!(grammar_match("What's the weather tomorrow").is_none());
    }
}
