use anyhow::{bail, Result};
use serde::Deserialize;
use radiobox_common::types::{ResolvedContent, ContentType, Tier};

use crate::config::Config;

const LIVE_DASH_MPD_BASE: &str = "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks";
const MEDIA_SELECTOR_BASE: &str =
    "https://open.live.bbc.co.uk/mediaselector/6/select/version/2.0/format/json/mediaset/apple-ipad-hls/vpid";

fn live_dash_mpd_base() -> String {
    std::env::var("RADIOBOX_LIVE_DASH_BASE_URL")
        .unwrap_or_else(|_| LIVE_DASH_MPD_BASE.to_string())
}

/// Resolve a live radio station to a DASH MPD URL via a deterministic BBC URL.
pub async fn resolve_live_radio(_cfg: &Config, station_id: &str, name: &str) -> Result<ResolvedContent> {
    let stream_url = format!("{}/{station_id}.mpd", live_dash_mpd_base());

    Ok(ResolvedContent {
        content_type: ContentType::LiveRadio,
        title: name.to_string(),
        stream_url,
        tier: Tier::BbcApi,
    })
}

/// Resolve an on-demand programme (VPID) to an HLS stream URL via MediaSelector.
pub async fn resolve_media_url(cfg: &Config, vpid: &str, title: &str) -> Result<ResolvedContent> {
    let client = cfg.proxied_client()?;
    let url = format!("{MEDIA_SELECTOR_BASE}/{vpid}");

    let resp = client.get(&url).send().await
        .map_err(|e| {
            if e.is_connect() {
                anyhow::anyhow!("SOCKS proxy not reachable — is the SSH tunnel running? (ssh -D 1080 -N user@vm)")
            } else {
                e.into()
            }
        })?;

    let status = resp.status();
    if status == reqwest::StatusCode::FORBIDDEN {
        bail!("Geo-blocked — VPN may not be connected in the VM");
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!("MediaSelector returned HTTP {status}: {body}");
    }

    let data: MediaSelectorResponse = resp.json().await?;

    // Find an HLS stream URL
    for media in &data.media {
        for connection in &media.connection {
            if connection.transfer_format.as_deref() == Some("hls") {
                if let Some(ref href) = connection.href {
                    return Ok(ResolvedContent {
                        content_type: ContentType::OnDemand,
                        title: title.to_string(),
                        stream_url: href.clone(),
                        tier: Tier::BbcApi,
                    });
                }
            }
        }
    }

    bail!("MediaSelector returned no playable HLS streams for {vpid}")
}

/// Check if the SOCKS proxy is reachable by making a simple request.
pub async fn check_proxy(proxy_url: &str) -> Result<()> {
    let proxy = reqwest::Proxy::all(proxy_url)?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(std::time::Duration::from_secs(5))
        .build()?;

    client.get("https://www.bbc.co.uk/").send().await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct MediaSelectorResponse {
    #[serde(default)]
    media: Vec<Media>,
}

#[derive(Debug, Deserialize)]
struct Media {
    #[serde(default)]
    connection: Vec<Connection>,
}

#[derive(Debug, Deserialize)]
struct Connection {
    href: Option<String>,
    #[serde(rename = "transferFormat")]
    transfer_format: Option<String>,
}
