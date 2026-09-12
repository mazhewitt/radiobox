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

impl PlaybackEnvelope {
    /// Fill the on-demand identity the ORCHESTRATOR chose when the resolver's
    /// play reply did not carry it.
    ///
    /// Mixed-deploy tolerance only: a resolver older than the play-response
    /// identity contract (`openspec/specs/episode-navigation/spec.md`,
    /// "Play responses and `GET /state` SHALL carry `programme_id` and
    /// `episode_pid`") answers `{state,title,source,started_at}`. Without
    /// this, `record_last_bbc` records an unidentified memory and the very
    /// next bare "play the one before" cannot be claimed. Never overwrites
    /// what the resolver did send — the resolver is the authority.
    pub fn backfill_on_demand_identity(&mut self, programme_id: &str, episode_pid: Option<&str>) {
        self.programme_id
            .get_or_insert_with(|| programme_id.to_string());
        if let Some(pid) = episode_pid {
            self.episode_pid.get_or_insert_with(|| pid.to_string());
        }
    }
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
    /// Emitted by `/resolve/chosen` when the request named an episode. Not
    /// consumed yet; declared so the contract conformance test keeps the
    /// wire and this type in step (contracts/resolver/resolve-chosen/*).
    #[serde(default)]
    pub episode_pid: Option<String>,
    #[serde(default)]
    pub vpid: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}
