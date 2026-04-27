use anyhow::{bail, Result};
use radiobox_common::types::{ContentType, ResolvedContent, Tier};
use radiobox_common::{podcasts, stations};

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

    // Tier 2: Deterministic BBC URL (preferred for host-local playback)
    if !force_live_radio_tier2_failure() {
        match tier2_api::resolve_live_radio(cfg, station_id, name).await {
            Ok(resolved) => return Ok(resolved),
            Err(e) => {
                eprintln!("Tier 2 (deterministic URL) failed: {e}");
                eprintln!("Falling back to Tier 3 (browser)...");
            }
        }
    } else {
        eprintln!("Tier 2 (deterministic URL) failed: forced by RADIOBOX_FORCE_LIVE_TIER2_FAIL");
        eprintln!("Falling back to Tier 3 (browser)...");
    }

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

    bail!("No live-radio path available for '{name}' (vpn={vpn}, browser={browser}). Start the SOCKS tunnel and/or bring the vm-service VPN+browser up.")
}

fn force_live_radio_tier2_failure() -> bool {
    matches!(
        std::env::var("RADIOBOX_FORCE_LIVE_TIER2_FAIL"),
        Ok(raw) if !matches!(raw.trim().to_ascii_lowercase().as_str(), "" | "0" | "false" | "no")
    )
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
    // Tier 3: resolve programme metadata via vm-service browser search
    let meta = tier3_browser::resolve_on_demand(cfg, name).await?;
    
    if meta.vpid.is_empty() {
        bail!("vm-service resolved '{}' but returned no VPID (url: {})", name, meta.url);
    }

    // MediaSelector requires the authenticated BBC browser session for on-demand.
    // Fetch it through vm-service's browser context rather than the laptop SOCKS client.
    match tier3_browser::resolve_media_url_via_browser(cfg, &meta.vpid, &meta.title).await {
        Ok(resolved) => Ok(resolved),
        Err(e) => {
            eprintln!("Tier 2 media resolution failed for vpid {}: {}", meta.vpid, e);
            bail!("Could not resolve media for '{}' (resolved to vpid {}): {}", name, meta.vpid, e);
        }
    }
}
