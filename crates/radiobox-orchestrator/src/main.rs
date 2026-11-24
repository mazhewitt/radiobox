mod client;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use radiobox_orchestrator::{config, server};
use radiobox_voice::eval::{Entry, Manifest};

#[derive(Parser)]
#[command(name = "radiobox", about = "Voice-controlled BBC audio player")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Play a BBC live radio station or podcast
    Play {
        /// Content to play (e.g. "radio4", "podcast in-our-time")
        args: Vec<String>,
    },
    /// Interpret a typed utterance and play the result
    Say {
        /// Natural-language command, e.g. "play Radio 4"
        text: Vec<String>,
    },
    /// Interpret a WAV recording and play the result
    Listen {
        /// Path to a WAV file
        path: std::path::PathBuf,
    },
    /// Prime the voice model so the first real command is warm
    VoiceWarmup,
    /// Run the voice eval corpus described by a manifest and print a report
    VoiceEval {
        /// Path to the manifest (defaults to `sounds/manifest.toml`)
        #[arg(long, default_value = "sounds/manifest.toml")]
        manifest: std::path::PathBuf,
        /// Run eval locally without calling the orchestrator HTTP surface.
        #[arg(long)]
        local: bool,
        /// Run eval remotely through the orchestrator HTTP `/say` endpoint.
        #[arg(long, conflicts_with_all = ["local", "remote_listen"])]
        remote: bool,
        /// Run eval remotely through the orchestrator HTTP `/listen` endpoint
        /// — exercises the full ASR + regex fast-path / gemma fallback chain.
        /// Use `RADIOBOX_ORCHESTRATOR_URL` to point at the target host.
        #[arg(long, conflicts_with_all = ["local", "remote"])]
        remote_listen: bool,
    },
    /// Run the orchestrator HTTP server
    Server,
    /// Check service status
    Status,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let cli = Cli::parse();

    match cli.command {
        Command::Play { args } => cmd_play(args).await,
        Command::Say { text } => cmd_say(text).await,
        Command::Listen { path } => cmd_listen(path).await,
        Command::VoiceWarmup => cmd_voice_warmup().await,
        Command::VoiceEval {
            manifest,
            local,
            remote,
            remote_listen,
        } => cmd_voice_eval(manifest, local, remote, remote_listen).await,
        Command::Server => cmd_server().await,
        Command::Status => cmd_status().await,
    }
}

async fn cmd_server() -> Result<()> {
    let cfg = config::Config::from_env()?;
    server::run_server(cfg).await
}

async fn cmd_play(args: Vec<String>) -> Result<()> {
    if args.is_empty() {
        bail!("Usage: radiobox play <station> or radiobox play audio <name>");
    }

    let client = client::OrchestratorClient::from_env()?;

    let (is_audio, name) =
        if args[0].eq_ignore_ascii_case("audio") || args[0].eq_ignore_ascii_case("podcast") {
            if args.len() < 2 {
                bail!("Usage: radiobox play audio <name>");
            }
            (true, args[1..].join(" "))
        } else {
            (false, args.join(" "))
        };

    let result = if is_audio {
        client.play_audio(&name).await?
    } else {
        client.play_live_radio(&name).await?
    };

    print_play_result(&result);
    Ok(())
}

async fn cmd_say(text: Vec<String>) -> Result<()> {
    if text.is_empty() {
        bail!("Usage: radiobox say \"<text>\"");
    }
    let text = text.join(" ");
    let client = client::OrchestratorClient::from_env()?;
    let (tool, result) = client.say(&text).await?;
    print_voice_result(&tool, &result);
    Ok(())
}

async fn cmd_listen(path: std::path::PathBuf) -> Result<()> {
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| anyhow::anyhow!("reading WAV file {}: {e}", path.display()))?;
    let client = client::OrchestratorClient::from_env()?;
    let (tool, result) = client.listen(&path, bytes).await?;
    print_voice_result(&tool, &result);
    Ok(())
}

async fn cmd_voice_warmup() -> Result<()> {
    let voice_cfg = radiobox_voice::VoiceConfig::default();
    let client = client::OrchestratorClient::from_env()?;
    let result = client.voice_warmup().await?;
    println!(
        "voice model '{}' warm ({}ms)",
        voice_cfg.model,
        result
            .get("duration_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default()
    );
    Ok(())
}

async fn cmd_voice_eval(
    manifest: std::path::PathBuf,
    local: bool,
    remote: bool,
    remote_listen: bool,
) -> Result<()> {
    if !manifest.exists() {
        bail!(
            "manifest not found at {} — see sounds/README.md for corpus layout",
            manifest.display()
        );
    }

    if remote_listen {
        return run_remote_listen_eval(manifest).await;
    }

    if remote {
        return run_remote_voice_eval(manifest).await;
    }

    if local || !remote {
        let voice_cfg = radiobox_voice::VoiceConfig::default();
        let report = radiobox_voice::eval::run(&manifest, &voice_cfg).await?;
        report.print();
    }

    Ok(())
}

async fn run_remote_listen_eval(manifest_path: std::path::PathBuf) -> Result<()> {
    let client = client::OrchestratorClient::from_env()?;
    let manifest: Manifest = radiobox_voice::eval::load_manifest(&manifest_path)?;
    let manifest_dir = manifest_path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    let mut passed = 0usize;
    let mut failures = Vec::new();
    let mut latencies_ms = Vec::new();

    for entry in &manifest.entries {
        let wav_path = manifest_dir.join(&entry.file);
        let bytes = match tokio::fs::read(&wav_path).await {
            Ok(b) => b,
            Err(err) => {
                failures.push(format!("{} — read failed: {err}", entry.file));
                continue;
            }
        };

        let start = std::time::Instant::now();
        let outcome = client.listen(&wav_path, bytes).await;
        let elapsed_ms = start.elapsed().as_millis();
        latencies_ms.push(elapsed_ms);

        match outcome {
            Ok((tool, result)) => {
                if entry.expect_unresolved {
                    failures.push(format!(
                        "{} — expected unresolved, got tool={tool} ({elapsed_ms}ms)",
                        entry.file
                    ));
                    continue;
                }

                let expected_tool = normalize_tool_name(&entry.tool);
                if tool != expected_tool {
                    failures.push(format!(
                        "{} — tool mismatch: expected {expected_tool}, got {tool} ({elapsed_ms}ms)",
                        entry.file
                    ));
                    continue;
                }

                let expected_entity = expected_entity(entry);
                let actual_entity = actual_entity_for_tool(&tool, &result);
                if !entity_matches(expected_entity.as_deref(), actual_entity.as_deref()) {
                    failures.push(format!(
                        "{} — entity mismatch: expected {:?}, got {:?} ({elapsed_ms}ms)",
                        entry.file, expected_entity, actual_entity
                    ));
                    continue;
                }

                passed += 1;
                println!("PASS  {} ({elapsed_ms}ms)", entry.file);
            }
            Err(err) => {
                if entry.expect_unresolved {
                    passed += 1;
                    println!(
                        "PASS  {} (unresolved as expected, {elapsed_ms}ms)",
                        entry.file
                    );
                } else {
                    failures.push(format!(
                        "{} — request failed: {err} ({elapsed_ms}ms)",
                        entry.file
                    ));
                }
            }
        }
    }

    let total = manifest.entries.len();
    let pct = if total == 0 {
        0.0
    } else {
        100.0 * passed as f64 / total as f64
    };

    let mut sorted = latencies_ms.clone();
    sorted.sort_unstable();
    let p50 = sorted.get(sorted.len() / 2).copied().unwrap_or(0);
    let p95 = sorted.get(sorted.len() * 95 / 100).copied().unwrap_or(0);

    println!("\n=== Voice eval report (remote-listen) ===");
    println!("Total: {total}, Passed: {passed} ({pct:.1}%)");
    println!("Wall-clock latency: p50={p50}ms p95={p95}ms");

    if !failures.is_empty() {
        println!("\nFailures:");
        for failure in &failures {
            println!("  {failure}");
        }
        bail!(
            "remote-listen voice eval failed: {}/{} failed",
            failures.len(),
            total
        );
    }

    Ok(())
}

async fn run_remote_voice_eval(manifest_path: std::path::PathBuf) -> Result<()> {
    let client = client::OrchestratorClient::from_env()?;
    let manifest: Manifest = radiobox_voice::eval::load_manifest(&manifest_path)?;

    let mut passed = 0usize;
    let mut failures = Vec::new();

    for entry in &manifest.entries {
        let utterance = match entry.transcript.as_deref() {
            Some(text) if !text.trim().is_empty() => text,
            _ => {
                failures.push(format!(
                    "{} — missing transcript (required for --remote eval)",
                    entry.file
                ));
                continue;
            }
        };

        match client.say(utterance).await {
            Ok((tool, result)) => {
                if entry.expect_unresolved {
                    failures.push(format!(
                        "{} — expected unresolved, got tool={}",
                        entry.file, tool
                    ));
                    continue;
                }

                let expected_tool = normalize_tool_name(&entry.tool);
                if tool != expected_tool {
                    failures.push(format!(
                        "{} — tool mismatch: expected {}, got {}",
                        entry.file, expected_tool, tool
                    ));
                    continue;
                }

                let expected_entity = expected_entity(entry);
                let actual_entity = actual_entity_for_tool(&tool, &result);
                if !entity_matches(expected_entity.as_deref(), actual_entity.as_deref()) {
                    failures.push(format!(
                        "{} — entity mismatch: expected {:?}, got {:?}",
                        entry.file, expected_entity, actual_entity
                    ));
                    continue;
                }

                passed += 1;
            }
            Err(err) => {
                if entry.expect_unresolved {
                    passed += 1;
                } else {
                    failures.push(format!("{} — request failed: {}", entry.file, err));
                }
            }
        }
    }

    let total = manifest.entries.len();
    let pct = if total == 0 {
        0.0
    } else {
        100.0 * passed as f64 / total as f64
    };
    println!("=== Voice eval report (remote) ===");
    println!("Total: {total}, Passed: {passed} ({pct:.1}%)");

    if !failures.is_empty() {
        println!("\nFailures:");
        for failure in &failures {
            println!("  {failure}");
        }
        bail!(
            "remote voice eval failed: {}/{} failed",
            failures.len(),
            total
        );
    }

    Ok(())
}

fn normalize_tool_name(tool: &str) -> String {
    match tool {
        other => other.to_string(),
    }
}

fn expected_entity(entry: &Entry) -> Option<String> {
    if normalize_tool_name(&entry.tool) == "playback_control" {
        entry.action.clone()
    } else {
        entry.entity.clone()
    }
}

fn actual_entity_for_tool(tool: &str, result: &serde_json::Value) -> Option<String> {
    let key = match tool {
        "play_live_radio" => "station_id",
        "play_audio" => "programme",
        "playback_control" => "action",
        "now_playing" => return None,
        _ => return None,
    };

    result
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
}

fn entity_matches(expected: Option<&str>, actual: Option<&str>) -> bool {
    match (expected, actual) {
        (None, None) => true,
        (Some(expected), Some(actual)) => {
            expected.eq_ignore_ascii_case(actual)
                || expected.to_ascii_lowercase().replace(' ', "_")
                    == actual.to_ascii_lowercase().replace(' ', "_")
        }
        _ => false,
    }
}

async fn cmd_status() -> Result<()> {
    let client = client::OrchestratorClient::from_env()?;
    let health = client.health().await?;

    println!(
        "orchestrator: ok, ollama: {}, resolver: {}",
        reachable_label(health["ollama"]["reachable"].as_bool().unwrap_or(false)),
        reachable_label(health["resolver"]["reachable"].as_bool().unwrap_or(false))
    );

    Ok(())
}

fn print_play_result(result: &serde_json::Value) {
    if let (Some(tier), Some(title)) = (
        result.get("tier").and_then(serde_json::Value::as_str),
        result.get("title").and_then(serde_json::Value::as_str),
    ) {
        println!("Resolved via {}: {}", pretty_tier(tier), title);
    } else if let Some(state) = result.get("state").and_then(serde_json::Value::as_str) {
        // No tier (e.g. live radio): still say what is playing.
        let what = result
            .get("title")
            .and_then(serde_json::Value::as_str)
            .or_else(|| result.get("station_id").and_then(serde_json::Value::as_str));
        match what {
            Some(what) => println!("{}: {}", capitalise(state), what),
            None => println!("{}", capitalise(state)),
        }
    }

    if let Some(stream_url) = result.get("stream_url").and_then(serde_json::Value::as_str) {
        if !stream_url.is_empty() {
            println!("Stream: {}", stream_url);
        }
    }

    if result
        .get("playback_status")
        .and_then(serde_json::Value::as_str)
        == Some("ok")
    {
        println!("Playback: ok");
    }
}

fn print_voice_result(tool: &str, result: &serde_json::Value) {
    if let Some(heard_text) = result.get("heard_text").and_then(serde_json::Value::as_str) {
        println!("Heard: {}", heard_text);
    }

    match tool {
        "playback_control" => {
            let state = result
                .get("playback")
                .and_then(|playback| playback.get("state"))
                .and_then(serde_json::Value::as_str)
                .or_else(|| result.get("state").and_then(serde_json::Value::as_str));
            if let Some(state) = state {
                println!("Playback: {}", state);
            }
        }
        _ => print_play_result(result),
    }
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn pretty_tier(tier: &str) -> &str {
    match tier {
        "tier1" => "Tier 1 (RSS)",
        "tier2" => "Tier 2 (BBC API)",
        "tier3" => "Tier 3 (Browser)",
        _ => tier,
    }
}

fn reachable_label(reachable: bool) -> &'static str {
    if reachable {
        "reachable"
    } else {
        "unreachable"
    }
}
