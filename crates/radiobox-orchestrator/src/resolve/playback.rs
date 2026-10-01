use radiobox_common::span::{current_turn_id, SpanGuard};
use serde_json::Value;
use uuid::Uuid;

use crate::config::Config;

use super::envelopes::PlaybackEnvelope;
use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

/// POST /pause — pause playback via the resolver.
pub async fn pause(cfg: &Config) -> Result<PlaybackEnvelope, ResolverError> {
    if cfg.dry_run {
        return Ok(PlaybackEnvelope {
            state: "paused".to_string(),
            title: Some("<dry-run>".to_string()),
            tier: None,
            source: None,
            position_s: None,
            duration_s: None,
            started_at: None,
            programme_id: None,
            episode_pid: None,
            error: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/pause", resolver_base(cfg));

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    serde_json::from_str(&body)
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse pause response: {e}")))
}

/// POST /unpause — unpause playback via the resolver.
pub async fn unpause(cfg: &Config) -> Result<Value, ResolverError> {
    if cfg.dry_run {
        return Ok(serde_json::json!({
            "state": "playing",
            "title": "<dry-run>",
        }));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/unpause", resolver_base(cfg));

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    serde_json::from_str(&body)
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse unpause response: {e}")))
}

/// POST /stop — stop playback via the resolver.
pub async fn stop(cfg: &Config) -> Result<PlaybackEnvelope, ResolverError> {
    if cfg.dry_run {
        return Ok(PlaybackEnvelope {
            state: "stopped".to_string(),
            title: Some("<dry-run>".to_string()),
            tier: None,
            source: None,
            position_s: None,
            duration_s: None,
            started_at: None,
            programme_id: None,
            episode_pid: None,
            error: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/stop", resolver_base(cfg));

    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.resolve", turn_id).attr("endpoint", "/stop");

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    span.end(true);
    serde_json::from_str(&body)
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse stop response: {e}")))
}
