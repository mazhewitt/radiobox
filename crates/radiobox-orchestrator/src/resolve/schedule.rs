use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, vm_client, with_turn_id_header};

/// Mode for `seek` requests against the resolver.
#[derive(Debug, Clone, Copy)]
pub enum SeekMode {
    /// Seek to an absolute timeline position (for on-demand content).
    Absolute,
    /// Live-rewind: seek backwards from the live edge by `position_s` seconds.
    /// Returns `SeekOutcome::OutOfBuffer` if the requested rewind exceeds the
    /// HLS sliding window.
    RelativeBackFromLive,
}

/// Outcome of a `POST /seek` request.
#[derive(Debug, Clone)]
pub enum SeekOutcome {
    Ok { rewound_s: Option<u32>, position_s: Option<u32> },
    OutOfBuffer { buffered_s: Option<u32> },
    NoActivePlayback,
}

/// POST /seek — seek playback position. Absolute mode is used for restart on
/// on-demand content (position_s=0). RelativeBackFromLive is used for live
/// radio restart (orchestrator computes delta_s from the BBC schedule).
pub async fn seek(
    cfg: &Config,
    position_s: u32,
    mode: SeekMode,
) -> Result<SeekOutcome, ResolverError> {
    if cfg.dry_run {
        return Ok(SeekOutcome::Ok {
            rewound_s: matches!(mode, SeekMode::RelativeBackFromLive).then_some(position_s),
            position_s: matches!(mode, SeekMode::Absolute).then_some(position_s),
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/seek", resolver_base(cfg));
    let mut body = serde_json::json!({ "position_s": position_s });
    if let SeekMode::RelativeBackFromLive = mode {
        body["mode"] = serde_json::Value::String("relative_back_from_live".to_string());
    }

    let resp = with_turn_id_header(client.post(&url))
        .json(&body)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let payload = resp.text().await.unwrap_or_default();

    if status == reqwest::StatusCode::CONFLICT {
        return Ok(SeekOutcome::NoActivePlayback);
    }
    if !status.is_success() {
        return Err(map_resolver_error(status, &payload));
    }

    // Resolver returns HTTP 200 for both ok:true and seek_out_of_buffer (the
    // latter is a soft refusal, not a server fault).
    let parsed: Value = serde_json::from_str(&payload)
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse seek response: {e}")))?;
    let ok = parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if ok {
        Ok(SeekOutcome::Ok {
            rewound_s: parsed.get("rewound_s").and_then(|v| v.as_u64()).map(|n| n as u32),
            position_s: parsed.get("position_s").and_then(|v| v.as_u64()).map(|n| n as u32),
        })
    } else {
        let buffered_s = parsed
            .get("error")
            .and_then(|e| e.get("buffered_s"))
            .and_then(|v| v.as_u64())
            .map(|n| n as u32);
        Ok(SeekOutcome::OutOfBuffer { buffered_s })
    }
}

/// A single programme entry in a BBC station schedule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Programme {
    pub pid: String,
    pub title: String,
    #[serde(rename = "start_time")]
    pub start_time: chrono::DateTime<chrono::Utc>,
    #[serde(rename = "end_time")]
    pub end_time: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schedule {
    pub programmes: Vec<Programme>,
}

/// GET /schedules/:station_pid/:date — fetch the BBC schedule via the resolver.
///
/// Date format: YYYY-MM-DD. The resolver gates this with `ensureVpnReady` and
/// proxies to BBC's `/schedules/<pid>/<date>.json`. Used by the restart-on-live
/// branch of `playback_control` to find the start of the currently airing
/// programme.
pub async fn schedule(
    cfg: &Config,
    station_pid: &str,
    date: chrono::NaiveDate,
) -> Result<Schedule, ResolverError> {
    if cfg.dry_run {
        let now = chrono::Utc::now();
        return Ok(Schedule {
            programmes: vec![Programme {
                pid: "dry-run-programme".to_string(),
                title: "<dry-run>".to_string(),
                start_time: now - chrono::Duration::minutes(30),
                end_time: now + chrono::Duration::minutes(30),
            }],
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!(
        "{}/schedules/{}/{}",
        resolver_base(cfg),
        station_pid,
        date.format("%Y-%m-%d")
    );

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
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse schedule response: {e}")))
}
