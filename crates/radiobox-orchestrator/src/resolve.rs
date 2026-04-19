use anyhow::{bail, Result};
use radiobox_common::{podcasts, stations};
use radiobox_common::types::{ContentType, ResolvedContent, Tier};

use crate::config::Config;
use crate::tier1_rss;
use crate::tier2_api;
use crate::tier3_browser;

/// Resolve a content request by trying tiers in order of simplicity.
pub async fn resolve(cfg: &Config, content_type: ContentType, name: &str) -> Result<ResolvedContent> {
    match content_type {
        ContentType::LiveRadio => resolve_live_radio(cfg, name).await,
        ContentType::Podcast => resolve_podcast(cfg, name).await,
        ContentType::OnDemand => resolve_on_demand(cfg, name).await,
    }
}

async fn resolve_live_radio(cfg: &Config, name: &str) -> Result<ResolvedContent> {
    let station_id = stations::resolve_station(name)
        .ok_or_else(|| {
            let available = stations::all_stations()
                .iter()
                .map(|(aliases, _)| format!("  {aliases}"))
                .collect::<Vec<_>>()
                .join("\n");
            anyhow::anyhow!("Unknown station '{name}'. Available stations:\n{available}")
        })?;

    let (vpn, browser) = match tier3_browser::check_vm_health(cfg).await {
        Ok(health) => {
            eprintln!(
                "vm-service health: vpn.connected={}, country={:?}, last_check={}, vpn.reason={:?}, browser.running={}, browser.reason={:?}",
                health.vpn.connected,
                health.vpn.detected_country,
                health.vpn.last_check,
                health.vpn.reason,
                health.browser.running,
                health.browser.reason,
            );
            (health.vpn.connected, health.browser.running)
        }
        Err(e) => {
            eprintln!("vm-service /health check failed: {e}. Treating VPN and browser as unavailable.");
            (false, false)
        }
    };

    // Tier 2: BBC API (requires proxy + VPN readiness)
    if cfg.socks_proxy.is_some() && vpn {
        match tier2_api::resolve_live_radio(cfg, station_id, name).await {
            Ok(resolved) => return Ok(resolved),
            Err(e) => {
                eprintln!("Tier 2 (BBC API) failed: {e}");
                eprintln!("Falling back to Tier 3 (browser)...");
            }
        }
    } else if cfg.socks_proxy.is_some() {
        eprintln!("Tier 2 skipped (VPN unavailable). Trying Tier 1 fallback...");
    } else {
        eprintln!("Tier 2 skipped (no SOCKS proxy). Trying Tier 3 (browser)...");
    }

    // Tier 3: browser via vm-service (requires VPN readiness AND browser running)
    if vpn && browser {
        let msg = tier3_browser::play_live_radio(cfg, station_id).await?;
        return Ok(ResolvedContent {
            content_type: ContentType::LiveRadio,
            title: msg,
            stream_url: String::new(), // browser handles playback directly
            tier: Tier::Browser,
        });
    }

    // Tier 1 fallback: direct live stream URL (best-effort, may still be geo-locked).
    if let Some(stream_url) = stations::fallback_live_stream_url(station_id) {
        let reason = if !vpn { "VPN unavailable" } else { "browser unavailable" };
        eprintln!("Tier 3 skipped ({reason}). Falling back to Tier 1 stream URL...");
        return Ok(ResolvedContent {
            content_type: ContentType::LiveRadio,
            title: name.to_string(),
            stream_url,
            tier: Tier::Rss,
        });
    }

    bail!("Tier 3 unavailable (vpn={vpn}, browser={browser}) and no Tier 1 fallback for station '{name}'")
}

async fn resolve_podcast(cfg: &Config, name: &str) -> Result<ResolvedContent> {
    // Try to resolve to a known programme ID
    let programme_id = podcasts::resolve_podcast(name);

    // Tier 1: RSS feed (if we have a programme ID)
    if let Some(pid) = programme_id {
        match tier1_rss::resolve_podcast(cfg, pid, name).await {
            Ok(resolved) => return Ok(resolved),
            Err(e) => {
                eprintln!("Tier 1 (RSS) failed: {e}");
                eprintln!("Falling back to Tier 3 (browser search)...");
            }
        }
    } else {
        eprintln!("Unknown podcast '{name}' — falling back to Tier 3 (browser search)...");
    }

    // Tier 3: search via vm-service
    let snapshot = tier3_browser::search(cfg, name).await?;
    println!("Search results:\n{snapshot}");
    bail!("Tier 3 search returned results above — automatic playback from search not yet implemented")
}

async fn resolve_on_demand(cfg: &Config, name: &str) -> Result<ResolvedContent> {
    // Tier 2 would go here when we have programme VPID resolution
    // For now, go straight to Tier 3 search
    eprintln!("On-demand resolution not yet implemented for Tier 2. Trying Tier 3 (browser search)...");
    let snapshot = tier3_browser::search(cfg, name).await?;
    println!("Search results:\n{snapshot}");
    bail!("Tier 3 search returned results above — automatic playback from search not yet implemented")
}
