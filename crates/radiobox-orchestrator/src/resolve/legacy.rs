use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_common::types::{ContentType, ResolvedContent};
use uuid::Uuid;

use crate::config::Config;

use super::envelopes::{PlaybackEnvelope, ResolveResponse};
use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, vm_client, with_turn_id_header};

/// Resolve a content name to a ResolvedContent (legacy /resolve endpoint).
pub async fn resolve(
    cfg: &Config,
    content_type: ContentType,
    name: &str,
) -> Result<ResolvedContent, ResolverError> {
    if cfg.dry_run {
        return Ok(ResolvedContent {
            content_type,
            title: name.to_string(),
            stream_url: format!("http://dry-run.invalid/{name}"),
            tier: radiobox_common::types::Tier::Rss,
        });
    }

    let body = serde_json::json!({
        "kind": match content_type {
            ContentType::LiveRadio => "live_radio",
            ContentType::Audio => "audio",
        },
        "name": name,
    });

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/resolve", resolver_base(cfg));

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    let resp: ResolveResponse = serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse resolve response: {e}"))
    })?;

    Ok(ResolvedContent {
        content_type: content_type.clone(),
        title: resp.title,
        stream_url: resp.stream_url,
        tier: match resp.tier.as_str() {
            "tier1" => radiobox_common::types::Tier::Rss,
            "tier2" => radiobox_common::types::Tier::BbcApi,
            "tier3" => radiobox_common::types::Tier::Browser,
            _ => radiobox_common::types::Tier::Rss,
        },
    })
}

/// POST /play — start playback via the resolver.
pub async fn play(
    cfg: &Config,
    content_type: ContentType,
    name: &str,
) -> Result<PlaybackEnvelope, ResolverError> {
    if cfg.dry_run {
        return Ok(PlaybackEnvelope {
            state: "playing".to_string(),
            title: Some(format!("<dry-run: {name}>")),
            tier: None,
            source: match content_type {
                ContentType::LiveRadio => Some("tier2".to_string()),
                ContentType::Audio => Some("tier3".to_string()),
            },
            position_s: None,
            duration_s: None,
            started_at: Some(chrono::Utc::now().to_rfc3339()),
            error: None,
        });
    }

    let body = serde_json::json!({
        "kind": match content_type {
            ContentType::LiveRadio => "live_radio",
            ContentType::Audio => "audio",
        },
        "name": name,
    });

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/play", resolver_base(cfg));

    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.resolve", turn_id)
        .attr("endpoint", "/play");

    let resp = with_turn_id_header(client.post(&url).json(&body))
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
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse play response: {e}")))
}
