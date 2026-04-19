use anyhow::{bail, Result};
use serde::Deserialize;
use serde_json::Value;

use crate::config::Config;

/// Navigate to a BBC Sounds live radio page and trigger playback via vm-service.
pub async fn play_live_radio(cfg: &Config, station_id: &str) -> Result<String> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;
    let sounds_url = format!("https://www.bbc.co.uk/sounds/play/live/{station_id}");

    // Navigate to the station page
    let resp = client.post(format!("{base}/navigate"))
        .json(&serde_json::json!({ "url": sounds_url }))
        .send().await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("vm-service /navigate failed (HTTP {}): {body}", status);
    }

    let nav: NavigateResponse = resp.json().await?;

    // Trigger playback via vm-service playback contract.
    // Retry briefly because BBC controls can hydrate a moment after navigation.
    let mut last_error: Option<String> = None;
    for attempt in 1..=3 {
        let resp = client.post(format!("{base}/playback/play"))
            .send().await?;

        if resp.status().is_success() {
            let playback: PlaybackResponse = resp.json().await?;
            if playback.state == "playing" || playback.state == "loading" {
                return Ok(format!(
                    "Playing in browser (state={}): {}",
                    playback.state,
                    nav.title.clone().unwrap_or_else(|| sounds_url.clone())
                ));
            }

            last_error = Some(format!(
                "vm-service /playback/play returned unexpected state '{}'; expected 'playing' or 'loading'",
                playback.state
            ));
        } else {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let state = fetch_playback_state(&client, base).await;

            if let Some(state) = state {
                // If playback is already active, treat Play-button miss as success.
                if state == "playing" || state == "loading" {
                    return Ok(format!(
                        "Playing in browser (state={}): {}",
                        state,
                        nav.title.clone().unwrap_or_else(|| sounds_url.clone())
                    ));
                }

                last_error = Some(format!(
                    "vm-service /playback/play failed (HTTP {}): {body}; playback_state={state}",
                    status
                ));
            } else {
                last_error = Some(format!(
                    "vm-service /playback/play failed (HTTP {}): {body}",
                    status
                ));
            }
        }

        if attempt < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        }
    }

    bail!(
        "{}",
        last_error.unwrap_or_else(|| "vm-service /playback/play failed for unknown reason".to_string())
    )
}

async fn fetch_playback_state(client: &reqwest::Client, base: &str) -> Option<String> {
    let resp = client
        .get(format!("{base}/playback/state"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }

    let payload: Value = resp.json().await.ok()?;
    payload
        .get("state")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Search BBC Sounds via the vm-service and return the a11y snapshot.
pub async fn search(cfg: &Config, query: &str) -> Result<String> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;

    let resp = client.post(format!("{base}/search"))
        .json(&serde_json::json!({ "query": query }))
        .send().await?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!("vm-service /search failed: {body}");
    }

    let result: SearchResponse = resp.json().await?;
    Ok(result.snapshot)
}

/// Check if the vm-service is reachable and return its status summary.
pub async fn check_status(cfg: &Config) -> Result<String> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;

    let resp = client.get(format!("{base}/status"))
        .timeout(std::time::Duration::from_secs(5))
        .send().await?;

    if !resp.status().is_success() {
        bail!("vm-service returned HTTP {}", resp.status());
    }

    let status: StatusResponse = resp.json().await?;
    let browser = if status.browser.state == "ready" { "browser up" } else { "browser down" };
    let url = status.page.as_ref()
        .and_then(|p| p.url.as_deref())
        .unwrap_or("no page loaded");
    Ok(format!("{browser}, {url}"))
}

#[derive(Debug, Deserialize)]
struct NavigateResponse {
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    snapshot: String,
}

#[derive(Debug, Deserialize)]
struct PlaybackResponse {
    state: String,
}

#[derive(Debug, Deserialize)]
struct StatusResponse {
    browser: BrowserStatus,
    #[serde(default)]
    page: Option<PageStatus>,
}

#[derive(Debug, Deserialize)]
struct BrowserStatus {
    state: String,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct PageStatus {
    url: Option<String>,
    title: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VmVpnReadiness {
    pub connected: bool,
    #[serde(default)]
    pub detected_country: Option<String>,
    pub last_check: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Query vm-service VPN readiness. Callers should treat errors as unavailable.
pub async fn check_vm_vpn_readiness(cfg: &Config) -> Result<VmVpnReadiness> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;

    let resp = client
        .get(format!("{base}/vm/vpn-readiness"))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await?;

    if !resp.status().is_success() {
        bail!("vm-service /vm/vpn-readiness returned HTTP {}", resp.status());
    }

    Ok(resp.json().await?)
}
