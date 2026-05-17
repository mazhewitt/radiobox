use anyhow::Result;
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_common::types::{ContentType, ResolvedContent};
use radiobox_common::TURN_ID_HEADER;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use uuid::Uuid;

use crate::config::Config;

/// Error types returned by the resolver HTTP API.
#[derive(Debug)]
pub enum ResolverError {
    UnknownEntity(String),
    ResolverUnreachable(String),
    VpnUnavailable(String),
    BrowserUnavailable(String),
    TierExhausted { message: String, tried: Vec<String> },
    UpstreamBad(String),
    Validation(String),
}

impl fmt::Display for ResolverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolverError::UnknownEntity(msg) => write!(f, "unknown entity: {msg}"),
            ResolverError::ResolverUnreachable(msg) => write!(f, "resolver unreachable: {msg}"),
            ResolverError::VpnUnavailable(msg) => write!(f, "vpn unavailable: {msg}"),
            ResolverError::BrowserUnavailable(msg) => write!(f, "browser unavailable: {msg}"),
            ResolverError::TierExhausted { message, tried } => {
                write!(f, "all tiers exhausted: {message} (tried: {tried:?})")
            }
            ResolverError::UpstreamBad(msg) => write!(f, "upstream error: {msg}"),
            ResolverError::Validation(msg) => write!(f, "validation error: {msg}"),
        }
    }
}

impl std::error::Error for ResolverError {}

/// Resolver error body as returned by /resolve and /play endpoints.
#[derive(Debug, Deserialize)]
struct ResolverErrorBody {
    error: ErrorDetails,
}

#[derive(Debug, Deserialize)]
struct ErrorDetails {
    kind: String,
    message: String,
    #[serde(default)]
    tried: Option<Vec<TriedTier>>,
}

#[derive(Debug, Deserialize)]
struct TriedTier {
    tier: String,
    reason: String,
}

/// Response envelope from the resolver's new playback endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackEnvelope {
    pub state: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub position_s: Option<f64>,
    #[serde(default)]
    pub duration_s: Option<f64>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub error: Option<PlaybackErrorDetails>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackErrorDetails {
    pub kind: String,
    pub message: String,
}

/// Response from the legacy /resolve endpoint (still used for content resolution).
#[derive(Debug, Deserialize)]
struct ResolveResponse {
    tier: String,
    title: String,
    stream_url: String,
    #[serde(default)]
    programme_id: Option<String>,
    #[serde(default)]
    vpid: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
}

fn vm_client(cfg: &Config) -> Result<reqwest::Client> {
    cfg.vm_client()
}

fn resolver_base(cfg: &Config) -> String {
    cfg.resolver_url.trim_end_matches('/').to_string()
}

fn with_turn_id_header(builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    if let Some(id) = current_turn_id() {
        builder.header(TURN_ID_HEADER, id.to_string())
    } else {
        builder
    }
}

fn map_resolver_error(status: reqwest::StatusCode, body: &str) -> ResolverError {
    if let Ok(err_body) = serde_json::from_str::<ResolverErrorBody>(body) {
        let tried = err_body
            .error
            .tried
            .map(|tiers| tiers.into_iter().map(|t| t.tier).collect::<Vec<_>>());
        return match err_body.error.kind.as_str() {
            "unknown_entity" => ResolverError::UnknownEntity(err_body.error.message),
            "tier_exhausted" => ResolverError::TierExhausted {
                message: err_body.error.message,
                tried: tried.unwrap_or_default(),
            },
            "vpn_unavailable" => ResolverError::VpnUnavailable(err_body.error.message),
            "browser_unavailable" => ResolverError::BrowserUnavailable(err_body.error.message),
            "validation" => ResolverError::Validation(err_body.error.message),
            _ => ResolverError::UpstreamBad(err_body.error.message),
        };
    }
    match status {
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => {
            ResolverError::UnknownEntity(format!("resolver rejected access: {body}"))
        }
        reqwest::StatusCode::NOT_FOUND => {
            ResolverError::UnknownEntity(format!("resolver returned 404: {body}"))
        }
        reqwest::StatusCode::UNPROCESSABLE_ENTITY | reqwest::StatusCode::BAD_GATEWAY => {
            ResolverError::UpstreamBad(format!("resolver error {status}: {body}"))
        }
        _ => ResolverError::ResolverUnreachable(format!("resolver returned {status}: {body}")),
    }
}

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
            error: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/pause", resolver_base(cfg));

    let resp = with_turn_id_header(client.post(&url))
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

    let resp = with_turn_id_header(client.post(&url))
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
            error: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/stop", resolver_base(cfg));

    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.resolve", turn_id)
        .attr("endpoint", "/stop");

    let resp = with_turn_id_header(client.post(&url))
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

    let resp = with_turn_id_header(client.post(&url))
        .json(&serde_json::json!({ "delta_db": delta_db }))
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }
    serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse duck response: {e}"))
    })
}

/// POST /volume/restore — undo a prior [`duck`] attenuation.
pub async fn restore(cfg: &Config) -> Result<Value, ResolverError> {
    if cfg.dry_run {
        return Ok(serde_json::json!({ "restored": true }));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/volume/restore", resolver_base(cfg));

    let resp = with_turn_id_header(client.post(&url))
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }
    serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse restore response: {e}"))
    })
}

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

/// POST /resolve/candidates — fetch ranked candidate list from the resolver.
///
/// Returns `(query, candidates)` where candidates are `{ programme_id, title, href }`.
pub async fn fetch_candidates(
    cfg: &Config,
    name: &str,
) -> Result<Vec<crate::ranking::Candidate>, ResolverError> {
    if cfg.dry_run {
        return Ok(vec![crate::ranking::Candidate {
            programme_id: "dry-run-id".to_string(),
            title: name.to_string(),
            href: format!("/sounds/play/dry-run-id"),
            source: None,
        }]);
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/resolve/candidates", resolver_base(cfg));

    let resp = client
        .post(&url)
        .json(&serde_json::json!({ "name": name }))
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    #[derive(Deserialize)]
    struct CandidatesResponse {
        candidates: Vec<crate::ranking::Candidate>,
    }

    let parsed: CandidatesResponse = serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse candidates response: {e}"))
    })?;

    Ok(parsed.candidates)
}

/// POST /resolve/chosen — resolve a pre-selected candidate to stream URL.
///
/// The orchestrator calls this after ranking to get the VPID + playable URL.
pub async fn resolve_chosen(
    cfg: &Config,
    candidate: &crate::ranking::Candidate,
) -> Result<ResolvedContent, ResolverError> {
    if cfg.dry_run {
        return Ok(ResolvedContent {
            content_type: radiobox_common::types::ContentType::Audio,
            title: candidate.title.clone(),
            stream_url: format!("http://dry-run.invalid/{}", candidate.programme_id),
            tier: radiobox_common::types::Tier::Browser,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/resolve/chosen", resolver_base(cfg));

    let resp = client
        .post(&url)
        .json(candidate)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    let resp_body: ResolveResponse = serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse resolve/chosen response: {e}"))
    })?;

    Ok(ResolvedContent {
        content_type: radiobox_common::types::ContentType::Audio,
        title: resp_body.title,
        stream_url: resp_body.stream_url,
        tier: match resp_body.tier.as_str() {
            "tier1" => radiobox_common::types::Tier::Rss,
            "tier2" => radiobox_common::types::Tier::BbcApi,
            _ => radiobox_common::types::Tier::Browser,
        },
    })
}

/// POST /play/chosen — resolve a pre-selected candidate and start playback.
///
/// Used by the orchestrator's ranked on-demand path after candidate selection.
pub async fn play_chosen(
    cfg: &Config,
    candidate: &crate::ranking::Candidate,
) -> Result<PlaybackEnvelope, ResolverError> {
    if cfg.dry_run {
        return Ok(PlaybackEnvelope {
            state: "playing".to_string(),
            title: Some(candidate.title.clone()),
            tier: None,
            source: Some("tier3".to_string()),
            position_s: None,
            duration_s: None,
            started_at: Some(chrono::Utc::now().to_rfc3339()),
            error: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/play/chosen", resolver_base(cfg));

    let resp = client
        .post(&url)
        .json(candidate)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    serde_json::from_str(&body)
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse play/chosen response: {e}")))
}

/// Search the BBC Sounds archive (still uses /resolve internally).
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

/// Result of a `POST /volume/host` request.
#[derive(Debug, Clone)]
pub struct HostVolumeResult {
    pub volume_percent: u8,
    pub clamped: bool,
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

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/volume/host", resolver_base(cfg));

    let resp = with_turn_id_header(client.post(&url))
        .json(&serde_json::json!({ "delta_percent": delta_percent }))
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    #[derive(serde::Deserialize)]
    struct HostVolumeResponse {
        volume_percent: u8,
        clamped: bool,
    }

    let parsed: HostVolumeResponse = serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse host_volume response: {e}"))
    })?;
    Ok(HostVolumeResult {
        volume_percent: parsed.volume_percent,
        clamped: parsed.clamped,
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

pub async fn search(cfg: &Config, query: &str) -> Result<String, ResolverError> {
    if cfg.dry_run {
        return Ok(format!("dry-run search for '{query}'"));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/resolve", resolver_base(cfg));

    let resp = client
        .get(&url)
        .query(&[("q", query)])
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let body = resp.text().await.unwrap_or_default();
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_resolver_error_unknown_entity() {
        let body = r#"{"error":{"kind":"unknown_entity","message":"not found"}}"#;
        let err = map_resolver_error(reqwest::StatusCode::NOT_FOUND, body);
        match err {
            ResolverError::UnknownEntity(msg) => assert_eq!(msg, "not found"),
            _ => panic!("expected UnknownEntity"),
        }
    }

    #[test]
    fn map_resolver_error_tier_exhausted() {
        let body = r#"{"error":{"kind":"tier_exhausted","message":"all failed","tried":[{"tier":"tier1","reason":"nope"}]}}"#;
        let err = map_resolver_error(reqwest::StatusCode::UNPROCESSABLE_ENTITY, body);
        match err {
            ResolverError::TierExhausted { message, tried } => {
                assert_eq!(message, "all failed");
                assert_eq!(tried, vec!["tier1"]);
            }
            _ => panic!("expected TierExhausted"),
        }
    }
}
