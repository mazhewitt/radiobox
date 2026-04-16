use anyhow::{bail, Result};
use radiobox_common::types::{ResolvedContent, Tier};

use crate::config::Config;

/// Play resolved content — either via mpv over SSH (Tier 1/2) or browser already started (Tier 3).
pub async fn play(cfg: &Config, content: &ResolvedContent) -> Result<()> {
    match content.tier {
        Tier::Browser => {
            // Tier 3: browser playback was already triggered during resolution
            println!("Playback started in browser");
            Ok(())
        }
        Tier::Rss | Tier::BbcApi => {
            // Tier 1/2: we have a stream URL, play via mpv over SSH
            play_via_mpv(cfg, &content.stream_url).await
        }
    }
}

async fn play_via_mpv(cfg: &Config, url: &str) -> Result<()> {
    let vm_ssh = cfg.vm_ssh.as_deref()
        .ok_or_else(|| anyhow::anyhow!("VM_SSH not configured — cannot start mpv playback"))?;

    println!("Starting mpv on VM via SSH...");

    let status = tokio::process::Command::new("ssh")
        .arg(vm_ssh)
        .arg("mpv")
        .arg("--no-video")
        .arg(url)
        .status()
        .await?;

    if !status.success() {
        bail!("mpv exited with {status}");
    }

    Ok(())
}
