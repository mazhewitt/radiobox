use anyhow::{bail, Result};

use crate::config::Config;

pub async fn play(cfg: &Config, url: &str) -> Result<()> {
    let vm_ssh = cfg
        .vm_ssh
        .as_deref()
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
