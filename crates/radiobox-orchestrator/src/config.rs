use anyhow::Result;

#[derive(Debug, Clone)]
pub struct Config {
    pub vm_service_url: String,
    pub socks_proxy: Option<String>,
    pub vm_ssh: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let vm_service_url = std::env::var("VM_SERVICE_URL")
            .unwrap_or_else(|_| "http://192.168.64.4:3000".to_string());

        let socks_proxy = std::env::var("SOCKS_PROXY").ok();
        let vm_ssh = std::env::var("VM_SSH").ok();

        if socks_proxy.is_none() {
            eprintln!("Warning: SOCKS_PROXY not set — Tier 2 (BBC API) will be unavailable");
        }
        if vm_ssh.is_none() {
            eprintln!("Warning: VM_SSH not set — mpv playback will be unavailable");
        }

        Ok(Self {
            vm_service_url,
            socks_proxy,
            vm_ssh,
        })
    }

    /// Build a reqwest client that routes through the SOCKS5 proxy (for Tier 2).
    pub fn proxied_client(&self) -> Result<reqwest::Client> {
        let proxy_url = self.socks_proxy.as_deref()
            .ok_or_else(|| anyhow::anyhow!("SOCKS proxy not configured — is the SSH tunnel running? (ssh -D 1080 -N user@vm)"))?;

        let proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|e| anyhow::anyhow!("Invalid SOCKS proxy URL '{}': {}", proxy_url, e))?;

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

    /// Build a client for talking to the vm-service (LAN, no proxy).
    pub fn vm_client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(Into::into)
    }
}
