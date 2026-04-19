mod tier1_rss;
mod tier2_api;
mod tier3_browser;
mod resolve;
mod playback;
mod config;
mod voice_bridge;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use radiobox_common::types::ContentType;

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
    },
    /// Check service status
    Status,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();

    match cli.command {
        Command::Play { args } => cmd_play(args).await,
        Command::Say { text } => cmd_say(text).await,
        Command::Listen { path } => cmd_listen(path).await,
        Command::VoiceWarmup => cmd_voice_warmup().await,
        Command::VoiceEval { manifest } => cmd_voice_eval(manifest).await,
        Command::Status => cmd_status().await,
    }
}

async fn cmd_play(args: Vec<String>) -> Result<()> {
    if args.is_empty() {
        bail!("Usage: radiobox play <station> or radiobox play podcast <name>");
    }

    let (content_type, name) = if args[0].eq_ignore_ascii_case("podcast") {
        if args.len() < 2 {
            bail!("Usage: radiobox play podcast <name>");
        }
        (ContentType::Podcast, args[1..].join(" "))
    } else {
        (ContentType::LiveRadio, args.join(" "))
    };

    let cfg = config::Config::from_env()?;
    let resolved = resolve::resolve(&cfg, content_type, &name).await?;

    println!("Resolved via {}: {}", resolved.tier, resolved.title);
    println!("Stream: {}", resolved.stream_url);

    playback::play(&cfg, &resolved).await?;
    Ok(())
}

async fn cmd_say(text: Vec<String>) -> Result<()> {
    if text.is_empty() {
        bail!("Usage: radiobox say \"<text>\"");
    }
    let text = text.join(" ");
    let voice_cfg = radiobox_voice::VoiceConfig::default();
    let cfg = config::Config::from_env()?;
    voice_bridge::run(
        &cfg,
        &voice_cfg,
        radiobox_voice::Input::Text(text),
    )
    .await
}

async fn cmd_listen(path: std::path::PathBuf) -> Result<()> {
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| anyhow::anyhow!("reading WAV file {}: {e}", path.display()))?;
    let voice_cfg = radiobox_voice::VoiceConfig::default();
    let cfg = config::Config::from_env()?;
    voice_bridge::run(
        &cfg,
        &voice_cfg,
        radiobox_voice::Input::Audio(bytes),
    )
    .await
}

async fn cmd_voice_warmup() -> Result<()> {
    let voice_cfg = radiobox_voice::VoiceConfig::default();
    let start = std::time::Instant::now();
    radiobox_voice::ollama::warmup(&voice_cfg).await?;
    println!(
        "voice model '{}' warm ({}ms)",
        voice_cfg.model,
        start.elapsed().as_millis()
    );
    Ok(())
}

async fn cmd_voice_eval(manifest: std::path::PathBuf) -> Result<()> {
    if !manifest.exists() {
        bail!(
            "manifest not found at {} — see sounds/README.md for corpus layout",
            manifest.display()
        );
    }
    let voice_cfg = radiobox_voice::VoiceConfig::default();
    let report = radiobox_voice::eval::run(&manifest, &voice_cfg).await?;
    report.print();
    Ok(())
}

async fn cmd_status() -> Result<()> {
    let cfg = config::Config::from_env()?;

    // Infrastructure: /health
    print!("vm-service: ");
    match tier3_browser::check_vm_health(&cfg).await {
        Ok(health) => {
            let vpn = if health.vpn.connected { "vpn up" } else { "vpn down" };
            let browser = if health.browser.running { "browser up" } else { "browser down" };
            println!("ok — {vpn}, {browser}");
        }
        Err(e) => println!("unreachable — {e}"),
    }

    // Application: /status (only meaningful if browser is up; error is reported verbatim)
    print!("vm-service app: ");
    match tier3_browser::check_status(&cfg).await {
        Ok(status) => {
            let url = status.page.url.as_deref().unwrap_or("no page loaded");
            println!("page={url}, playback={}", status.playback.state);
        }
        Err(e) => println!("unavailable — {e}"),
    }

    // SOCKS proxy
    print!("SOCKS proxy: ");
    match &cfg.socks_proxy {
        Some(proxy) => {
            match tier2_api::check_proxy(proxy).await {
                Ok(()) => println!("ok ({proxy})"),
                Err(e) => println!("unreachable ({proxy}) — {e}"),
            }
        }
        None => println!("not configured (SOCKS_PROXY not set)"),
    }

    Ok(())
}
