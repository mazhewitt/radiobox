use serde::Deserialize;
use serde_json::Value;

use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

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
        .map_err(|e| ResolverError::UpstreamBad(format!("failed to parse state response: {e}")))
}

/// The parts of the `/state` envelope the episode cursor cares about
/// (design D2): is something playing, of which programme, and which episode.
///
/// Every field is optional — `/state` collapses to `{ "state": "idle" }` on
/// stop and on EOF, and live radio never carries `programme_id` /
/// `episode_pid` at all.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct PlaybackSnapshot {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub programme_id: Option<String>,
    #[serde(default)]
    pub episode_pid: Option<String>,
}

impl PlaybackSnapshot {
    /// Typed read of a `/state` envelope. Unknown or malformed shapes read as
    /// "nothing usable" rather than an error: the cursor then falls through to
    /// the listing's `last_played_at`.
    pub fn from_envelope(envelope: &Value) -> Self {
        serde_json::from_value(envelope.clone()).unwrap_or_default()
    }

    /// Is the resolver on an episode right now? `paused` counts: the user is
    /// still pointing at what they hear (design D2 rule 1).
    pub fn is_active(&self) -> bool {
        matches!(self.state.as_deref(), Some("playing") | Some("paused"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_reads_state_programme_and_episode() {
        let snap = PlaybackSnapshot::from_envelope(&serde_json::json!({
            "state": "playing",
            "title": "More or Less",
            "programme_id": "b006qshd",
            "episode_pid": "m0016abc"
        }));

        assert_eq!(
            snap,
            PlaybackSnapshot {
                state: Some("playing".to_string()),
                programme_id: Some("b006qshd".to_string()),
                episode_pid: Some("m0016abc".to_string()),
            }
        );
        assert!(snap.is_active());
    }

    #[test]
    fn an_idle_envelope_has_no_episode_and_is_not_active() {
        let snap = PlaybackSnapshot::from_envelope(&serde_json::json!({ "state": "idle" }));

        assert_eq!(snap.programme_id, None);
        assert_eq!(snap.episode_pid, None);
        assert!(!snap.is_active());
    }

    #[test]
    fn paused_is_active_but_stopped_is_not() {
        for (state, active) in [("playing", true), ("paused", true), ("stopped", false)] {
            let snap = PlaybackSnapshot::from_envelope(&serde_json::json!({ "state": state }));
            assert_eq!(snap.is_active(), active, "state {state}");
        }
    }

    #[test]
    fn a_non_object_envelope_reads_as_nothing_usable() {
        let snap = PlaybackSnapshot::from_envelope(&serde_json::json!("nope"));

        assert_eq!(snap, PlaybackSnapshot::default());
        assert!(!snap.is_active());
    }
}
