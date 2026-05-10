//! HTTP client for the satellite (wakeword) container's loopback API.
//!
//! Today the only endpoints in scope are `/chime/start` and `/chime/stop`,
//! used by the timer-fire flow (`voice-timers` change, Section 4). The
//! satellite is on the same host as the orchestrator container per
//! `project_radiobox` memory; we always reach it via loopback.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::Config;

/// Default request timeout. The satellite returns synchronously when the
/// chime WAV finishes playing OR the satellite-side auto-silence timer
/// (60s, see voice-timers §4.3) elapses. We pad by ~5s so we never time
/// out the client BEFORE the satellite's own auto-silence fires.
const CHIME_REQUEST_TIMEOUT: Duration = Duration::from_secs(70);

#[derive(Debug)]
pub enum SatelliteError {
    /// Could not reach the satellite HTTP endpoint at all (connect refused,
    /// DNS, timeout, etc).
    Unreachable(String),
    /// Satellite responded with a non-2xx status.
    HttpError { status: u16, body: String },
    /// Satellite returned a body the orchestrator could not parse.
    BadResponse(String),
}

impl std::fmt::Display for SatelliteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SatelliteError::Unreachable(m) => write!(f, "satellite unreachable: {m}"),
            SatelliteError::HttpError { status, body } => {
                write!(f, "satellite returned HTTP {status}: {body}")
            }
            SatelliteError::BadResponse(m) => write!(f, "satellite bad response: {m}"),
        }
    }
}

impl std::error::Error for SatelliteError {}

#[derive(Debug, Clone, Serialize)]
struct ChimeStartBody {
    wav_file: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChimeStartResponse {
    /// True if the chime played to completion; false if the satellite-side
    /// auto-silence timer (60s) elapsed first or the chime was interrupted
    /// by a `/chime/stop` call.
    #[serde(default)]
    pub completed: bool,
    /// True if the playback ended early because someone called `/chime/stop`.
    #[serde(default)]
    pub interrupted: bool,
    /// Milliseconds the WAV played for. Useful for diagnostics.
    #[serde(default)]
    pub played_ms: u64,
}

/// POST `/chime/start` — block until the satellite finishes playing the
/// chime WAV (or the satellite-side auto-silence elapses). The satellite
/// is responsible for routing the WAV to `RADIOBOX_CHIME_DEVICE`.
pub async fn chime_start(
    cfg: &Config,
    wav_file: &str,
) -> Result<ChimeStartResponse, SatelliteError> {
    if cfg.dry_run {
        return Ok(ChimeStartResponse { completed: true, interrupted: false, played_ms: 0 });
    }
    let client = reqwest::Client::builder()
        .timeout(CHIME_REQUEST_TIMEOUT)
        .build()
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let url = format!("{}/chime/start", cfg.satellite_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&ChimeStartBody { wav_file: wav_file.to_string() })
        .send()
        .await
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(SatelliteError::HttpError { status: status.as_u16(), body });
    }
    serde_json::from_str(&body).map_err(|e| SatelliteError::BadResponse(e.to_string()))
}

/// POST `/chime/stop` — interrupt any in-flight chime playback. Returns
/// 200 even if no chime was playing.
pub async fn chime_stop(cfg: &Config) -> Result<(), SatelliteError> {
    if cfg.dry_run {
        return Ok(());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let url = format!("{}/chime/stop", cfg.satellite_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .send()
        .await
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(SatelliteError::HttpError { status: status.as_u16(), body });
    }
    Ok(())
}
