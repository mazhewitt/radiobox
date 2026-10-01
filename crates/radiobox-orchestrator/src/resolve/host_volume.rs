use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

/// Result of a `POST /volume/host` request.
#[derive(Debug, Clone)]
pub struct HostVolumeResult {
    pub volume_percent: u8,
    pub clamped: bool,
}

#[derive(serde::Deserialize)]
struct HostVolumeResponse {
    volume_percent: u8,
    clamped: bool,
}

/// POST /volume/host with an arbitrary JSON body; parse `{ volume_percent, clamped }`.
async fn post_volume_host_with_body(
    cfg: &Config,
    body: serde_json::Value,
) -> Result<HostVolumeResult, ResolverError> {
    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/volume/host", resolver_base(cfg));

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&body)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(map_resolver_error(status, &text));
    }

    let parsed: HostVolumeResponse = serde_json::from_str(&text).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse host_volume response: {e}"))
    })?;
    Ok(HostVolumeResult {
        volume_percent: parsed.volume_percent,
        clamped: parsed.clamped,
    })
}

/// POST /volume/host — adjust the host ALSA mixer by `delta_percent`.
///
/// `delta_percent` is in `[-100, 100]`: positive raises volume, negative
/// lowers it. The resolver shells out to `amixer sset Master <delta>%[+|-]`
/// and returns the post-adjustment volume and whether it was clamped.
pub async fn host_volume(
    cfg: &Config,
    delta_percent: i32,
) -> Result<HostVolumeResult, ResolverError> {
    if cfg.dry_run {
        // Clamp to [0, 100] in dry-run to mirror resolver behaviour.
        let raw = 50i32 + delta_percent;
        let clamped_val = raw.clamp(0, 100) as u8;
        let clamped = raw != clamped_val as i32;
        return Ok(HostVolumeResult {
            volume_percent: clamped_val,
            clamped,
        });
    }

    post_volume_host_with_body(cfg, serde_json::json!({ "delta_percent": delta_percent })).await
}

/// POST /volume/host — set the host ALSA mixer to an absolute `absolute_percent`.
///
/// `absolute_percent` is `[0, 100]` (u8 ensures non-negative; the resolver
/// clamps values above 100). Returns the post-set volume and whether it was
/// clamped.
pub async fn host_volume_absolute(
    cfg: &Config,
    absolute_percent: u8,
) -> Result<HostVolumeResult, ResolverError> {
    if cfg.dry_run {
        let clamped = absolute_percent > 100;
        let volume_percent = absolute_percent.min(100);
        return Ok(HostVolumeResult {
            volume_percent,
            clamped,
        });
    }

    post_volume_host_with_body(
        cfg,
        serde_json::json!({ "absolute_percent": absolute_percent }),
    )
    .await
}
