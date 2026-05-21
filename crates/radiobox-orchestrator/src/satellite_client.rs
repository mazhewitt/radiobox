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
        return Ok(ChimeStartResponse {
            completed: true,
            interrupted: false,
            played_ms: 0,
        });
    }
    let client = reqwest::Client::builder()
        .timeout(CHIME_REQUEST_TIMEOUT)
        .build()
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let url = format!("{}/chime/start", cfg.satellite_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&ChimeStartBody {
            wav_file: wav_file.to_string(),
        })
        .send()
        .await
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(SatelliteError::HttpError {
            status: status.as_u16(),
            body,
        });
    }
    serde_json::from_str(&body).map_err(|e| SatelliteError::BadResponse(e.to_string()))
}

/// Outcome of a `/play-canned/<id>` call. Distinguishes "phrase id not in
/// the satellite manifest" (404) — for which the orchestrator falls back to
/// Piper — from transport-level errors.
#[derive(Debug)]
pub enum PlayCannedOutcome {
    /// Satellite accepted the request and dispatched WAV playback in a
    /// background thread. `duration_ms` is the round-trip RPC time.
    Dispatched { duration_ms: u64 },
    /// Satellite reports the manifest doesn't contain this id (HTTP 404)
    /// or the manifest is empty (HTTP 503). Caller should fall back to Piper.
    NotAvailable { reason: &'static str },
}

/// POST `/play-canned/<id>` — fire-and-forget request that dispatches a
/// baked canned WAV on the satellite's canned-ack ALSA sink. Returns 202 on
/// success, 404 on unknown id, 503 on empty manifest.
pub async fn play_canned(
    cfg: &Config,
    phrase_id: &str,
) -> Result<PlayCannedOutcome, SatelliteError> {
    if cfg.dry_run {
        return Ok(PlayCannedOutcome::Dispatched { duration_ms: 0 });
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let url = format!(
        "{}/play-canned/{}",
        cfg.satellite_url.trim_end_matches('/'),
        phrase_id
    );
    let started = std::time::Instant::now();
    let resp = client
        .post(&url)
        .send()
        .await
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;
    let duration_ms = started.elapsed().as_millis() as u64;

    let status = resp.status();
    if status == reqwest::StatusCode::ACCEPTED {
        return Ok(PlayCannedOutcome::Dispatched { duration_ms });
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(PlayCannedOutcome::NotAvailable {
            reason: "unknown_canned_id",
        });
    }
    if status == reqwest::StatusCode::SERVICE_UNAVAILABLE {
        return Ok(PlayCannedOutcome::NotAvailable {
            reason: "manifest_empty",
        });
    }
    let body = resp.text().await.unwrap_or_default();
    Err(SatelliteError::HttpError {
        status: status.as_u16(),
        body,
    })
}

/// POST `/chime/duck` — attenuate the in-flight chime by `delta_db` dB.
/// Returns `true` if a chime was active and attenuated, `false` if no
/// chime was playing. Best-effort: a transport error is propagated; an
/// empty/200-without-`ducked` body falls back to `false`.
pub async fn chime_duck(cfg: &Config, delta_db: u32) -> Result<bool, SatelliteError> {
    if cfg.dry_run {
        return Ok(false);
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let url = format!("{}/chime/duck", cfg.satellite_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&serde_json::json!({ "delta_db": delta_db }))
        .send()
        .await
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(SatelliteError::HttpError {
            status: status.as_u16(),
            body,
        });
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| SatelliteError::BadResponse(e.to_string()))?;
    Ok(parsed
        .get("ducked")
        .and_then(|v| v.as_bool())
        .unwrap_or(false))
}

/// POST `/chime/restore` — restore the in-flight chime to full volume.
/// Returns `true` if a chime was active and restored, `false` if there
/// was nothing to restore.
pub async fn chime_restore(cfg: &Config) -> Result<bool, SatelliteError> {
    if cfg.dry_run {
        return Ok(false);
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let url = format!("{}/chime/restore", cfg.satellite_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .send()
        .await
        .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(SatelliteError::HttpError {
            status: status.as_u16(),
            body,
        });
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| SatelliteError::BadResponse(e.to_string()))?;
    Ok(parsed
        .get("restored")
        .and_then(|v| v.as_bool())
        .unwrap_or(false))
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
        return Err(SatelliteError::HttpError {
            status: status.as_u16(),
            body,
        });
    }
    Ok(())
}
