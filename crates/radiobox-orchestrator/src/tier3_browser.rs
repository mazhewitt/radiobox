use anyhow::{bail, Result};
use serde::Deserialize;

use crate::config::Config;

/// Navigate to a BBC Sounds live radio page and click play via the vm-service.
pub async fn play_live_radio(cfg: &Config, station_id: &str) -> Result<String> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;
    let sounds_url = format!("https://www.bbc.co.uk/sounds/play/live:{station_id}");

    // Navigate to the station page
    let resp = client.post(format!("{base}/navigate"))
        .json(&serde_json::json!({ "url": sounds_url }))
        .send().await?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!("vm-service /navigate failed: {body}");
    }

    let nav: NavigateResponse = resp.json().await?;

    // Click the play button
    let resp = client.post(format!("{base}/action"))
        .json(&serde_json::json!({ "role": "button", "name": "Play" }))
        .send().await?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!("vm-service /action (play) failed: {body}");
    }

    Ok(format!("Playing in browser: {}", nav.title.unwrap_or(sounds_url)))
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
