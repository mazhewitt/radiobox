use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

/// Mode for `seek` requests against the resolver.
#[derive(Debug, Clone, Copy)]
pub enum SeekMode {
    /// Seek to an absolute timeline position (for on-demand content).
    Absolute,
    /// Live-rewind: seek backwards from the live edge by `position_s` seconds.
    /// Returns `SeekOutcome::OutOfBuffer` if the requested rewind exceeds the
    /// HLS sliding window.
    RelativeBackFromLive,
    /// Return to the live edge of currently-playing live radio. The resolver
    /// swaps from the manifest-shim URL back to BBC's master live URL when
    /// mpv is currently rewound; on the master URL already it is a no-op.
    /// Used by the back-to-live skill (live-radio-rewind-via-manifest-shim).
    LiveEdge,
}

/// Outcome of a `POST /seek` request.
#[derive(Debug, Clone)]
pub enum SeekOutcome {
    Ok {
        rewound_s: Option<u32>,
        position_s: Option<u32>,
        swapped: Option<bool>,
    },
    OutOfBuffer {
        buffered_s: Option<u32>,
    },
    /// HTTP 200 `ok:false` with any `error.kind` other than
    /// `seek_out_of_buffer` (e.g. `internal`: a shim swap that failed). A
    /// failure, never an out-of-buffer refusal (live-rewind-lands-on-target).
    Failed {
        message: String,
    },
    NoActivePlayback,
    /// `mode: "live_edge"` issued while no live radio is playing (state
    /// idle/stopped or current content not live-radio). The resolver returns
    /// HTTP 409 with `no_active_live_playback`.
    NoActiveLivePlayback,
}

/// The `ok:false` body of a `/seek` 200 is out-of-buffer only when the
/// resolver says so; anything else is a failure, carried with its kind and
/// message for the logs.
fn seek_failure_message(parsed: &Value) -> Option<String> {
    let error = parsed.get("error");
    let kind = error.and_then(|e| e.get("kind")).and_then(|v| v.as_str());
    if kind == Some("seek_out_of_buffer") {
        return None;
    }
    let message = error
        .and_then(|e| e.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Some(format!("{}: {message}", kind.unwrap_or("unknown")))
}

/// POST /seek — seek playback position. Absolute mode is used for restart on
/// on-demand content (position_s=0). RelativeBackFromLive is used for live
/// radio restart (orchestrator computes delta_s from the BBC schedule).
/// LiveEdge requests no position; the resolver returns swapped:true if it
/// performed a shim→master URL swap and false if mpv was already on master.
pub async fn seek(
    cfg: &Config,
    position_s: u32,
    mode: SeekMode,
) -> Result<SeekOutcome, ResolverError> {
    if cfg.dry_run {
        return Ok(SeekOutcome::Ok {
            rewound_s: matches!(mode, SeekMode::RelativeBackFromLive).then_some(position_s),
            position_s: matches!(mode, SeekMode::Absolute).then_some(position_s),
            swapped: matches!(mode, SeekMode::LiveEdge).then_some(true),
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/seek", resolver_base(cfg));
    let body = match mode {
        SeekMode::Absolute => serde_json::json!({ "position_s": position_s }),
        SeekMode::RelativeBackFromLive => {
            serde_json::json!({ "position_s": position_s, "mode": "relative_back_from_live" })
        }
        SeekMode::LiveEdge => serde_json::json!({ "mode": "live_edge" }),
    };

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&body)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let payload = resp.text().await.unwrap_or_default();

    if status == reqwest::StatusCode::CONFLICT {
        // Disambiguate based on the error kind in the body.
        if let Ok(parsed) = serde_json::from_str::<Value>(&payload) {
            let kind = parsed
                .get("error")
                .and_then(|e| e.get("kind"))
                .and_then(|v| v.as_str());
            if kind == Some("no_active_live_playback") {
                return Ok(SeekOutcome::NoActiveLivePlayback);
            }
        }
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
            rewound_s: whole_seconds(parsed.get("rewound_s")),
            position_s: whole_seconds(parsed.get("position_s")),
            swapped: parsed.get("swapped").and_then(|v| v.as_bool()),
        })
    } else if let Some(message) = seek_failure_message(&parsed) {
        Ok(SeekOutcome::Failed { message })
    } else {
        let buffered_s = parsed
            .get("error")
            .and_then(|e| e.get("buffered_s"))
            .and_then(|v| v.as_u64())
            .map(|n| n as u32);
        Ok(SeekOutcome::OutOfBuffer { buffered_s })
    }
}

/// Seconds from a resolver seek answer, floored to whole seconds. The
/// resolver reports mpv's float positions (e.g. a clamp to a snapshot of
/// 6.4 s segments gives `21598.4`), so an integer-only parse would read a
/// fractional value as missing.
fn whole_seconds(v: Option<&Value>) -> Option<u32> {
    v.and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|n| n.floor() as u32)
}

/// Mode for the `seek_relative` request. The resolver maps these to
/// `relative_on_demand` and `relative_within_buffer` respectively.
#[derive(Debug, Clone, Copy)]
pub enum RelativeSeekKind {
    OnDemand,
    WithinBuffer,
}

/// Outcome of a `seek_relative` resolver call. Combines the on-demand
/// (clamped) and live (status) response shapes into a single enum.
#[derive(Debug, Clone)]
pub enum RelativeSeekOutcome {
    /// Seek completed cleanly. `clamped` is `"begin"`, `"end"`, or `None`.
    Ok {
        position_s: Option<u32>,
        clamped: Option<String>,
    },
    /// Resolver reports nothing playing or stopped (HTTP 409).
    NothingPlaying,
    /// Resolver rejected the mode because the current content is the
    /// wrong kind (live for `OnDemand`, on-demand for `WithinBuffer`).
    WrongKind,
    /// Forward seek on live radio while already at the live edge.
    AtLiveEdge,
    /// Forward seek on live radio crossed the live edge → shim→master swap.
    SwappedToLive,
    /// Seek exceeded the seekable buffer (rewind past oldest, or forward
    /// past available buffer on the shim before a swap could happen).
    OutOfBuffer,
    /// HTTP 200 `ok:false` with any other `error.kind` — see
    /// [`SeekOutcome::Failed`].
    Failed { message: String },
}

/// POST /seek with `mode: "relative_on_demand"` or
/// `mode: "relative_within_buffer"`. The resolver does arithmetic and
/// clamping, so the orchestrator only sends the signed delta.
pub async fn seek_relative(
    cfg: &Config,
    delta_s: i32,
    kind: RelativeSeekKind,
) -> Result<RelativeSeekOutcome, ResolverError> {
    if cfg.dry_run {
        return Ok(RelativeSeekOutcome::Ok {
            position_s: Some(delta_s.unsigned_abs()),
            clamped: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/seek", resolver_base(cfg));
    let mode = match kind {
        RelativeSeekKind::OnDemand => "relative_on_demand",
        RelativeSeekKind::WithinBuffer => "relative_within_buffer",
    };
    let body = serde_json::json!({ "delta_s": delta_s, "mode": mode });

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&body)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let payload = resp.text().await.unwrap_or_default();

    if status == reqwest::StatusCode::CONFLICT {
        if let Ok(parsed) = serde_json::from_str::<Value>(&payload) {
            let err_kind = parsed
                .get("error")
                .and_then(|e| e.get("kind"))
                .and_then(|v| v.as_str());
            if err_kind == Some("wrong_kind") || err_kind == Some("no_active_live_playback") {
                return Ok(RelativeSeekOutcome::WrongKind);
            }
        }
        return Ok(RelativeSeekOutcome::NothingPlaying);
    }
    if !status.is_success() {
        return Err(map_resolver_error(status, &payload));
    }

    let parsed: Value = serde_json::from_str(&payload).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse seek_relative response: {e}"))
    })?;
    let ok = parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if !ok {
        return Ok(match seek_failure_message(&parsed) {
            None => RelativeSeekOutcome::OutOfBuffer,
            Some(message) => RelativeSeekOutcome::Failed { message },
        });
    }

    let result = parsed.get("result").unwrap_or(&parsed);
    let status_str = result.get("status").and_then(|v| v.as_str());
    if status_str == Some("at_live_edge") {
        return Ok(RelativeSeekOutcome::AtLiveEdge);
    }
    if status_str == Some("swapped_to_live") {
        return Ok(RelativeSeekOutcome::SwappedToLive);
    }

    let position_s = result
        .get("position_s")
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);
    let clamped = result
        .get("clamped")
        .and_then(|v| v.as_str())
        .map(String::from);
    Ok(RelativeSeekOutcome::Ok {
        position_s,
        clamped,
    })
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

    let resp = resolver_request(&client, reqwest::Method::GET, &url)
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
