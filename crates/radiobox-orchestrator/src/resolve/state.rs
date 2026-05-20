use serde_json::Value;

use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, vm_client};

/// GET /state — query current playback state from the resolver.
pub async fn playback_state(cfg: &Config) -> Result<Value, ResolverError> {
    if cfg.dry_run {
        return Ok(serde_json::json!({
            "state": "playing",
            "title": "<dry-run>",
        }));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/state", resolver_base(cfg));

    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    serde_json::from_str(&body)
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse state response: {e}")))
}
