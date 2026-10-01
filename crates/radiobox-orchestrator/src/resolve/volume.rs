use serde_json::Value;

use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

/// POST /volume/duck — attenuate playback volume by `delta_db`.
///
/// Used by `voice-timers` (Section 4) to lower radio volume while a
/// timer chime plays, then [`restore`] it on chime end. Per design
/// Decision 3 this is **volume attenuation, not pause**: live HLS
/// segments must keep rotating so the listener returns to the same
/// point in the broadcast.
pub async fn duck(cfg: &Config, delta_db: u32) -> Result<Value, ResolverError> {
    if cfg.dry_run {
        return Ok(serde_json::json!({ "ducked": true, "delta_db": delta_db }));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/volume/duck", resolver_base(cfg));

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&serde_json::json!({ "delta_db": delta_db }))
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }
    serde_json::from_str(&body)
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse duck response: {e}")))
}

/// POST /volume/restore — undo a prior [`duck`] attenuation.
pub async fn restore(cfg: &Config) -> Result<Value, ResolverError> {
    if cfg.dry_run {
        return Ok(serde_json::json!({ "restored": true }));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/volume/restore", resolver_base(cfg));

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
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse restore response: {e}")))
}
