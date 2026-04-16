mod tier1_rss;
mod tier2_api;
mod tier3_browser;
mod resolve;
mod playback;
mod config;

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
    /// Check service status
    Status,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();

    match cli.command {
        Command::Play { args } => cmd_play(args).await,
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

async fn cmd_status() -> Result<()> {
    let cfg = config::Config::from_env()?;

    // Check vm-service
    print!("vm-service: ");
    match tier3_browser::check_status(&cfg).await {
        Ok(status) => println!("ok — {}", status),
        Err(e) => println!("unreachable — {e}"),
    }

    // Check SOCKS proxy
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
