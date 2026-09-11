use serde::{Deserialize, Serialize};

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
    pub programme_id: Option<String>,
    #[serde(default)]
    pub episode_pid: Option<String>,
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
pub(super) struct ResolveResponse {
    pub tier: String,
    pub title: String,
    pub stream_url: String,
    #[serde(default)]
    pub programme_id: Option<String>,
    #[serde(default)]
    pub vpid: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}
