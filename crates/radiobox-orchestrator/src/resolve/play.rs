use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_common::types::ContentType;
use uuid::Uuid;

use crate::config::Config;

use super::envelopes::PlaybackEnvelope;
use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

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
            programme_id: None,
            episode_pid: None,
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
    let span = SpanGuard::start("orchestrator", "orch.resolve", turn_id).attr("endpoint", "/play");

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&body)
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
