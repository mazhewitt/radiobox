use anyhow::{bail, Result};
use radiobox_common::types::{ContentType, ResolvedContent, Tier};
use serde::Deserialize;
use serde_json::Value;

use crate::config::Config;

const MEDIA_SELECTOR_BROWSER_BASE: &str =
    "https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid";

/// Navigate to a BBC Sounds live radio page and trigger playback via vm-service.
/// Caller is responsible for having verified VPN + browser readiness via check_vm_health.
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
/// Caller is responsible for having verified VPN + browser readiness via check_vm_health.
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

/// Resolve an on-demand programme via browser-assisted search in vm-service.
pub async fn resolve_on_demand(cfg: &Config, query: &str) -> Result<OnDemandMetadata> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;

    let resp = client.get(format!("{base}/resolve/on-demand"))
        .query(&[("query", query)])
        .send().await?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        bail!("No matching programme found for query: {}", query);
    }

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!("vm-service /resolve/on-demand failed: {body}");
    }

    Ok(resp.json().await?)
}

/// Resolve an on-demand playable-item ID to an HLS URL via MediaSelector,
/// fetched inside the vm-service browser session so BBC auth cookies are in scope.
pub async fn resolve_media_url_via_browser(cfg: &Config, playable_id: &str, title: &str) -> Result<ResolvedContent> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;
    let media_selector_url = format!("{MEDIA_SELECTOR_BROWSER_BASE}:{playable_id}/format/json/cors/1");
    let script = format!(
        r#"fetch("{media_selector_url}").then(async (response) => {{
            const body = await response.json();
            return {{ status: response.status, body }};
        }})"#
    );

    let resp = client
        .post(format!("{base}/evaluate"))
        .json(&serde_json::json!({ "script": script }))
        .send()
        .await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("vm-service /evaluate failed while fetching MediaSelector (HTTP {}): {body}", status);
    }

    let payload: Value = resp.json().await?;
    let result = payload
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("vm-service /evaluate returned no result"))?;

    let status = result
        .get("status")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow::anyhow!("MediaSelector browser fetch returned no HTTP status"))?;

    let body = result
        .get("body")
        .ok_or_else(|| anyhow::anyhow!("MediaSelector browser fetch returned no body"))?;

    if status == reqwest::StatusCode::FORBIDDEN.as_u16() as u64 {
        bail!("Geo-blocked — VPN may not be connected in the VM")
    }

    if !(200..300).contains(&status) {
        bail!(
            "MediaSelector via browser returned HTTP {}: {}",
            status,
            serde_json::to_string(body).unwrap_or_else(|_| body.to_string())
        );
    }

    if let Some(hls_url) = first_hls_stream_url(body) {
        return Ok(ResolvedContent {
            content_type: ContentType::OnDemand,
            title: title.to_string(),
            stream_url: hls_url,
            tier: Tier::BbcApi,
        });
    }

    let result_code = body
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    bail!("MediaSelector via browser returned no playable HLS streams for {playable_id} (result={result_code})")
}

fn first_hls_stream_url(body: &Value) -> Option<String> {
    let media = body.get("media")?.as_array()?;
    for item in media {
        let connections = item.get("connection")?.as_array()?;
        for connection in connections {
            if connection.get("transferFormat").and_then(Value::as_str) == Some("hls") {
                if let Some(href) = connection.get("href").and_then(Value::as_str) {
                    return Some(href.to_string());
                }
            }
        }
    }
    None
}

/// Query vm-service `/status` for application state (session, page, playback).
pub async fn check_status(cfg: &Config) -> Result<StatusResponse> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;

    let resp = client
        .get(format!("{base}/status"))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await?;

    if !resp.status().is_success() {
        bail!("vm-service /status returned HTTP {}", resp.status());
    }

    Ok(resp.json().await?)
}

pub async fn playback_control(cfg: &Config, action: &str) -> Result<Value> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;
    let path = match action {
        "pause" => "/playback/pause",
        "resume" => "/playback/play",
        "stop" => "/playback/stop",
        other => bail!("unsupported playback control action: {other}"),
    };

    let resp = client.post(format!("{base}{path}")).send().await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("vm-service {path} failed (HTTP {}): {body}", status);
    }

    Ok(resp.json().await?)
}

pub async fn playback_state(cfg: &Config) -> Result<Value> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;

    let resp = client.get(format!("{base}/playback/state")).send().await?;
    if !resp.status().is_success() {
        bail!("vm-service /playback/state returned HTTP {}", resp.status());
    }

    Ok(resp.json().await?)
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
pub struct OnDemandMetadata {
    pub title: String,
    pub id: String,
    pub vpid: String,
    pub url: String,
}

#[derive(Debug, Deserialize)]
struct PlaybackResponse {
    state: String,
}

#[derive(Debug, Deserialize)]
pub struct StatusResponse {
    pub page: PageStatus,
    pub playback: PlaybackStatus,
}

#[derive(Debug, Deserialize)]
pub struct PageStatus {
    pub url: Option<String>,
    #[allow(dead_code)]
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PlaybackStatus {
    pub state: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceHealth {
    pub vpn: VpnHealth,
    pub browser: BrowserHealth,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VpnHealth {
    pub connected: bool,
    pub detected_country: Option<String>,
    pub last_check: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BrowserHealth {
    pub running: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Query vm-service infrastructure health (VPN and browser readiness).
/// Callers should treat errors as unavailable.
pub async fn check_vm_health(cfg: &Config) -> Result<ServiceHealth> {
    let client = cfg.vm_client()?;
    let base = &cfg.vm_service_url;

    let resp = client
        .get(format!("{base}/health"))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await?;

    if !resp.status().is_success() {
        bail!("vm-service /health returned HTTP {}", resp.status());
    }

    Ok(resp.json().await?)
}

#[cfg(test)]
mod tests {
    use super::first_hls_stream_url;
    use serde_json::json;

    #[test]
    fn picks_first_hls_stream_url() {
        let body = json!({
            "media": [
                {
                    "connection": [
                        { "transferFormat": "dash", "href": "https://example.invalid/audio.mpd" },
                        { "transferFormat": "hls", "href": "https://example.invalid/audio.m3u8" }
                    ]
                }
            ]
        });

        assert_eq!(
            first_hls_stream_url(&body).as_deref(),
            Some("https://example.invalid/audio.m3u8")
        );
    }

    #[test]
    fn returns_none_without_hls_connection() {
        let body = json!({
            "media": [
                {
                    "connection": [
                        { "transferFormat": "dash", "href": "https://example.invalid/audio.mpd" }
                    ]
                }
            ]
        });

        assert_eq!(first_hls_stream_url(&body), None);
    }
}
