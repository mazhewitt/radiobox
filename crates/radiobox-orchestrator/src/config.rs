use anyhow::{bail, Result};
use std::borrow::Cow;
use std::net::SocketAddr;

use crate::playback::PlaybackTarget;

#[derive(Debug, Clone)]
pub struct Config {
    pub http_listen: String,
    pub resolver_url: String,
    pub socks_proxy: Option<String>,
    pub vm_ssh: Option<String>,
    pub playback_target: PlaybackTarget,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let http_listen = std::env::var("RADIOBOX_HTTP_LISTEN")
            .unwrap_or_else(|_| "0.0.0.0:8080".to_string());
        validate_listen_addr(&http_listen)?;

        let resolver_url = std::env::var("RADIOBOX_RESOLVER_URL")
            .or_else(|_| std::env::var("RESOLVER_URL"))
            .or_else(|_| {
                let res = std::env::var("VM_SERVICE_URL");
                if res.is_ok() {
                    eprintln!("Warning: VM_SERVICE_URL is deprecated. Use RESOLVER_URL instead.");
                }
                res
            })
            .unwrap_or_else(|_| "http://127.0.0.1:3000".to_string());

        let socks_proxy = std::env::var("SOCKS_PROXY").ok();
        let vm_ssh = std::env::var("VM_SSH").ok();

        let playback_target = match std::env::var("RADIOBOX_PLAYBACK_TARGET") {
            Ok(v) => parse_playback_target(&v)?,
            Err(_) => PlaybackTarget::VmMpv,
        };

        if socks_proxy.is_none() {
            eprintln!("Warning: SOCKS_PROXY not set — on-demand Tier 2 and proxy-backed playback checks may be unavailable");
        }
        if vm_ssh.is_none() && matches!(playback_target, PlaybackTarget::VmMpv) {
            eprintln!("Warning: VM_SSH not set — mpv playback will be unavailable");
        }

        Ok(Self {
            http_listen,
            resolver_url,
            socks_proxy,
            vm_ssh,
            playback_target,
        })
    }

    /// Build a reqwest client that routes through the SOCKS5 proxy (for Tier 2).
    pub fn proxied_client(&self) -> Result<reqwest::Client> {
        let proxy_url = self.socks_proxy.as_deref()
            .ok_or_else(|| anyhow::anyhow!("SOCKS proxy not configured — is the SSH tunnel running? (ssh -D 1080 -N user@vm)"))?;
        let proxy_url = normalize_socks_proxy_url(proxy_url);

        let proxy = reqwest::Proxy::all(proxy_url.as_ref())
            .map_err(|e| anyhow::anyhow!("Invalid SOCKS proxy URL '{}': {}", proxy_url.as_ref(), e))?;

        reqwest::Client::builder()
            .proxy(proxy)
            .user_agent("BBCSounds/2.7.0.16036 (Android 14; samsung SM-S928B)")
            .build()
            .map_err(Into::into)
    }

    /// Build a plain reqwest client (for Tier 1 RSS, no proxy needed).
    pub fn plain_client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder()
            .build()
            .map_err(Into::into)
    }

    /// Build a client for talking to the resolver (LAN, no proxy).
    pub fn vm_client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(Into::into)
    }

    pub fn listen_addr(&self) -> Result<SocketAddr> {
        validate_listen_addr(&self.http_listen)
    }
}

pub(crate) fn normalize_socks_proxy_url(proxy_url: &str) -> Cow<'_, str> {
    if let Some(rest) = proxy_url.strip_prefix("socks5://") {
        Cow::Owned(format!("socks5h://{rest}"))
    } else {
        Cow::Borrowed(proxy_url)
    }
}

fn parse_playback_target(raw: &str) -> Result<PlaybackTarget> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" => Ok(PlaybackTarget::LocalMpv),
        "vm" => Ok(PlaybackTarget::VmMpv),
        "dry_run" | "dry-run" | "dryrun" => Ok(PlaybackTarget::DryRun),
        other => bail!(
            "RADIOBOX_PLAYBACK_TARGET='{other}' is not a valid value (expected one of: local, vm, dry_run)"
        ),
    }
}

fn validate_listen_addr(raw: &str) -> Result<SocketAddr> {
    raw.parse::<SocketAddr>().map_err(|e| {
        anyhow::anyhow!(
            "RADIOBOX_HTTP_LISTEN='{raw}' is not a valid listen address (expected host:port): {e}"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::normalize_socks_proxy_url;

    #[test]
    fn upgrades_socks5_to_remote_dns() {
        assert_eq!(
            normalize_socks_proxy_url("socks5://127.0.0.1:1080").as_ref(),
            "socks5h://127.0.0.1:1080"
        );
    }

    #[test]
    fn leaves_other_proxy_schemes_unchanged() {
        assert_eq!(
            normalize_socks_proxy_url("socks5h://127.0.0.1:1080").as_ref(),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            normalize_socks_proxy_url("http://127.0.0.1:3128").as_ref(),
            "http://127.0.0.1:3128"
        );
    }
}
