use anyhow::{bail, Result};
use std::borrow::Cow;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub http_listen: String,
    pub resolver_url: String,
    pub socks_proxy: Option<String>,
    pub vm_ssh: Option<String>,
    pub dry_run: bool,
    pub tts_url: String,
    pub tts_enabled: bool,
    pub tts_timeout_secs: u64,
    pub whatsapp_bridge_url: String,
    /// Per-host JID for the shopping-list group. Empty if unset — the
    /// `add_to_shopping_list` handler returns a typed validation error in
    /// that case, surfaced via spoken TTS.
    pub shopping_list_group_jid: String,
    /// JSON file used to persist single-timer state across orchestrator
    /// restarts. See `voice-timers/design.md` Decision 2.
    pub timer_state_path: PathBuf,
    /// Base URL of the satellite (wakeword) container's loopback HTTP
    /// server (default `http://127.0.0.1:8081`). Used by the timer-chime
    /// trigger to reach the satellite's `/chime/start` endpoint.
    pub satellite_url: String,
    /// WAV file (filename only — resolved relative to `RADIOBOX_CHIME_DIR`
    /// inside the satellite image, default `/usr/share/radiobox/chimes/`)
    /// played when a timer fires. Operator-overridable via env.
    pub chime_file: String,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let http_listen =
            std::env::var("RADIOBOX_HTTP_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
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

        // TTS configuration
        let tts_url = std::env::var("RADIOBOX_TTS_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8091".to_string());
        let tts_enabled = std::env::var("RADIOBOX_TTS_ENABLED")
            .map(|v| matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        let tts_timeout_secs = std::env::var("RADIOBOX_TTS_TIMEOUT_SECS")
            .map(|v| v.parse().unwrap_or(10))
            .unwrap_or(10); // Conservative default timeout

        // RADIOBOX_PLAYBACK_TARGET is removed — reject it if set
        if let Ok(old_target) = std::env::var("RADIOBOX_PLAYBACK_TARGET") {
            bail!(
                "RADIOBOX_PLAYBACK_TARGET='{old_target}' is no longer supported. \
                 The orchestrator now delegates all playback to the resolver. \
                 Use RADIOBOX_DRY_RUN=true for CI tests."
            );
        }

        let dry_run = std::env::var("RADIOBOX_DRY_RUN")
            .map(|v| matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        if socks_proxy.is_none() {
            tracing::warn!("SOCKS_PROXY not set — on-demand Tier 2 and proxy-backed playback checks may be unavailable");
        }

        let whatsapp_bridge_url = std::env::var("RADIOBOX_WHATSAPP_BRIDGE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8092".to_string());

        // Misconfig surfaces on first send (bridge has no HTTP list_chats —
        // see design.md D6). We just log the value here so operators see it
        // in the journal; an empty value is a typed validation error per call.
        let shopping_list_group_jid =
            std::env::var("RADIOBOX_SHOPPING_LIST_GROUP_JID").unwrap_or_default();
        if shopping_list_group_jid.is_empty() {
            tracing::warn!(
                "RADIOBOX_SHOPPING_LIST_GROUP_JID is empty — add_to_shopping_list calls will fail \
                 with validation errors until a per-host JID is configured"
            );
        } else {
            tracing::info!(
                jid = %shopping_list_group_jid,
                "shopping-list group JID configured"
            );
        }

        let timer_state_path = std::env::var("RADIOBOX_TIMER_STATE_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/timer.json"));

        let satellite_url = std::env::var("RADIOBOX_SATELLITE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8081".to_string());

        let chime_file =
            std::env::var("RADIOBOX_CHIME_FILE").unwrap_or_else(|_| "timer-fire.wav".to_string());

        Ok(Self {
            http_listen,
            resolver_url,
            socks_proxy,
            vm_ssh,
            dry_run,
            tts_url,
            tts_enabled,
            tts_timeout_secs,
            whatsapp_bridge_url,
            shopping_list_group_jid,
            timer_state_path,
            satellite_url,
            chime_file,
        })
    }

    /// Build a reqwest client that routes through the SOCKS5 proxy (for Tier 2).
    pub fn proxied_client(&self) -> Result<reqwest::Client> {
        let proxy_url = self.socks_proxy.as_deref().ok_or_else(|| {
            anyhow::anyhow!(
                "SOCKS proxy not configured — is the SSH tunnel running? (ssh -D 1080 -N user@vm)"
            )
        })?;
        let proxy_url = normalize_socks_proxy_url(proxy_url);

        let proxy = reqwest::Proxy::all(proxy_url.as_ref()).map_err(|e| {
            anyhow::anyhow!("Invalid SOCKS proxy URL '{}': {}", proxy_url.as_ref(), e)
        })?;

        reqwest::Client::builder()
            .proxy(proxy)
            .user_agent("BBCSounds/2.7.0.16036 (Android 14; samsung SM-S928B)")
            .build()
            .map_err(Into::into)
    }

    /// Build a plain reqwest client (for Tier 1 RSS, no proxy needed).
    pub fn plain_client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder().build().map_err(Into::into)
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
