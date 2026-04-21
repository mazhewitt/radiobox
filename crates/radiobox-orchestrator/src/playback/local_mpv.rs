use anyhow::{bail, Result};
use std::sync::OnceLock;

pub async fn play(url: &str, socks_proxy: Option<&str>) -> Result<()> {
    ensure_mpv_available().await?;

    let direct_status = head_direct_status(url).await.ok();
    let needs_proxy = direct_status.map_or(true, |s| !(200..400).contains(&s));
    let proxy_flag = if needs_proxy {
        let proxy = socks_proxy.ok_or_else(|| {
            let reason = match direct_status {
                Some(s) => format!("returned {s}"),
                None => "failed (connection error)".to_string(),
            };
            anyhow::anyhow!(
                "Direct HEAD on {url} {reason} (likely UK geo-gated or broken upstream URL) \
                 and SOCKS_PROXY is not set. Start the SSH SOCKS tunnel and export \
                 SOCKS_PROXY=socks5://localhost:1080."
            )
        })?;
        Some(format!("--http-proxy={proxy}"))
    } else {
        None
    };

    println!(
        "Starting local mpv ({})",
        if proxy_flag.is_some() { "via SOCKS proxy" } else { "direct" }
    );

    let mut cmd = tokio::process::Command::new("mpv");
    cmd.arg("--no-video");
    if let Some(flag) = &proxy_flag {
        cmd.arg(flag);
    }
    cmd.arg(url);

    let status = cmd.status().await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            mpv_missing_error()
        } else {
            anyhow::anyhow!("failed to spawn mpv: {e}")
        }
    })?;

    if !status.success() {
        bail!("mpv exited with {status}");
    }

    Ok(())
}

async fn head_direct_status(url: &str) -> Result<u16> {
    let client = reqwest::Client::builder()
        .build()
        .map_err(|e| anyhow::anyhow!("building reqwest client: {e}"))?;
    let resp = client
        .head(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("HEAD {url} failed: {e}"))?;
    Ok(resp.status().as_u16())
}

async fn ensure_mpv_available() -> Result<()> {
    static CHECKED: OnceLock<Result<(), String>> = OnceLock::new();
    if let Some(cached) = CHECKED.get() {
        return cached.clone().map_err(|m| anyhow::anyhow!(m));
    }

    let result = match tokio::process::Command::new("mpv")
        .arg("--version")
        .output()
        .await
    {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(format!(
            "`mpv --version` exited with status {} — install mpv (`brew install mpv` on macOS, `apt-get install mpv` on Debian)",
            out.status
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(mpv_missing_message().to_string())
        }
        Err(e) => Err(format!("checking mpv availability: {e}")),
    };

    let _ = CHECKED.set(result.clone());
    result.map_err(|m| anyhow::anyhow!(m))
}

fn mpv_missing_error() -> anyhow::Error {
    anyhow::anyhow!(mpv_missing_message())
}

fn mpv_missing_message() -> &'static str {
    "mpv not found on $PATH — install it: `brew install mpv` (macOS) or `apt-get install mpv` (Debian)"
}
