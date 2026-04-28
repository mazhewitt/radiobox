use anyhow::{bail, Result};
use radiobox_common::types::{ContentType, ResolvedContent, Tier};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Config;

#[derive(Debug, Clone)]
pub enum ResolverError {
    UnknownEntity(String),
    TierExhausted { message: String, tried: Vec<String> },
    VpnUnavailable(String),
    BrowserUnavailable(String),
    UpstreamBad(String),
    Validation(String),
    ResolverUnreachable(String),
}

impl std::fmt::Display for ResolverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownEntity(msg) => write!(f, "Unknown entity: {msg}"),
            Self::TierExhausted { message, tried } => {
                if tried.is_empty() {
                    write!(f, "Tier exhausted: {message}")
                } else {
                    write!(f, "Tier exhausted: {message} (tried: {})", tried.join(", "))
                }
            }
            Self::VpnUnavailable(msg) => write!(f, "VPN unavailable: {msg}"),
            Self::BrowserUnavailable(msg) => write!(f, "Browser unavailable: {msg}"),
            Self::UpstreamBad(msg) => write!(f, "Upstream bad: {msg}"),
            Self::Validation(msg) => write!(f, "Validation error: {msg}"),
            Self::ResolverUnreachable(msg) => write!(f, "Resolver unreachable: {msg}"),
        }
    }
}

impl std::error::Error for ResolverError {}

#[derive(Serialize)]
struct ResolveRequest<'a> {
    kind: &'a str,
    name: &'a str,
}

#[derive(Deserialize)]
struct ResolveResponse {
    tier: String,
    title: String,
    #[serde(default)]
    stream_url: String,
}

#[derive(Deserialize)]
struct ResolverErrorBody {
    error: ResolverErrorDetail,
}

#[derive(Deserialize)]
struct ResolverErrorDetail {
    kind: String,
    message: String,
    #[serde(default)]
    tried: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    snapshot: String,
}

pub async fn resolve(cfg: &Config, content_type: ContentType, name: &str) -> std::result::Result<ResolvedContent, ResolverError> {
    let client = match cfg.vm_client() {
        Ok(c) => c,
        Err(e) => return Err(ResolverError::ResolverUnreachable(e.to_string())),
    };

    let kind_str = match content_type {
        ContentType::LiveRadio => "live_radio",
        ContentType::Podcast => "podcast",
        ContentType::OnDemand => "on_demand",
    };

    let req = ResolveRequest {
        kind: kind_str,
        name,
    };

    let url = format!("{}/resolve", cfg.resolver_url.trim_end_matches('/'));
    
    let res = client.post(&url).json(&req).send().await.map_err(|e| {
        ResolverError::ResolverUnreachable(format!("Failed to contact resolver: {e}"))
    })?;

    if res.status().is_success() {
        let payload: ResolveResponse = res.json().await.map_err(|e| {
            ResolverError::UpstreamBad(format!("Failed to parse resolver response: {e}"))
        })?;

        let tier = match payload.tier.as_str() {
            "tier1" => Tier::Rss,
            "tier2" => Tier::BbcApi,
            "tier3" => Tier::Browser,
            _ => Tier::Browser 
        };

        Ok(ResolvedContent {
            content_type,
            title: payload.title,
            stream_url: payload.stream_url,
            tier,
        })
    } else {
        let status = res.status();
        let payload: ResolverErrorBody = res.json().await.map_err(|e| {
            ResolverError::UpstreamBad(format!("Failed to parse resolver error body (status {status}): {e}"))
        })?;

        let msg = payload.error.message;
        match payload.error.kind.as_str() {
            "unknown_entity" => Err(ResolverError::UnknownEntity(msg)),
            "tier_exhausted" => {
                let tried = payload.error.tried.into_iter().map(|v| v.to_string()).collect();
                Err(ResolverError::TierExhausted { message: msg, tried })
            }
            "vpn_unavailable" => Err(ResolverError::VpnUnavailable(msg)),
            "browser_unavailable" => Err(ResolverError::BrowserUnavailable(msg)),
            "upstream_bad" => Err(ResolverError::UpstreamBad(msg)),
            "validation" => Err(ResolverError::Validation(msg)),
            other => Err(ResolverError::UpstreamBad(format!("Unknown error kind '{other}': {msg}"))),
        }
    }
}

pub async fn search(cfg: &Config, query: &str) -> Result<String> {
    let client = cfg.vm_client()?;
    let base = &cfg.resolver_url;

    let resp = client.post(format!("{base}/search"))
        .json(&serde_json::json!({ "query": query }))
        .send().await?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!("resolver /search failed: {body}");
    }

    let result: SearchResponse = resp.json().await?;
    Ok(result.snapshot)
}

pub async fn playback_control(cfg: &Config, action: &str) -> Result<Value> {
    let client = cfg.vm_client()?;
    let base = &cfg.resolver_url;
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
        bail!("resolver {path} failed (HTTP {}): {body}", status);
    }

    Ok(resp.json().await?)
}

pub async fn playback_state(cfg: &Config) -> Result<Value> {
    let client = cfg.vm_client()?;
    let base = &cfg.resolver_url;

    let resp = client.get(format!("{base}/playback/state")).send().await?;
    if !resp.status().is_success() {
        bail!("resolver /playback/state returned HTTP {}", resp.status());
    }

    Ok(resp.json().await?)
}
