//! Single owner of provider-aware dispatch for the playback verbs that branch
//! on `current_provider`: skip, restart, volume, back-to-live, and the
//! Spotify branch of pause/stop/resume. Each per-verb
//! function reads `current_provider` from `ServerState` and routes internally
//! to the Spotify client or to `resolve::*` (including `schedule_cache`
//! lookups for BBC live rewind). Callers — `skills/playback_control/*` (voice)
//! and `http/playback.rs::execute_playback_control` (MCP) — are thin adapters
//! that translate input shapes, call into `playback_ops::*`, and wrap the
//! structured outcome enum (or `PlaybackOpsError`) into their envelope.
//!
//! `back_to_live` exposes two functions (`back_to_live_precheck` and
//! `back_to_live_seek`) instead of one so the voice adapter can run the seek
//! in parallel with its Piper TTS while the MCP adapter calls them
//! sequentially — preserving the audible-gap mitigation from the
//! pre-refactor voice path.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlaybackOpsError {
    #[error("spotify_unauthorised: {0}")]
    SpotifyUnauthorised(String),
    #[error("spotify_no_active_session: no active playback session")]
    SpotifyNoActiveSession,
    #[error("spotify_device_not_found: {0}")]
    SpotifyDeviceNotFound(String),
    #[error("spotify_skip_failed: {0}")]
    SpotifySkipFailed(String),
    #[error("spotify_restart_failed: {0}")]
    SpotifyRestartFailed(String),
    #[error("resolver_seek_failed: {0}")]
    ResolverSeekFailed(String),
    #[error("resolver_volume_failed: {0}")]
    ResolverVolumeFailed(String),
}

// Submodules land in later task groups (tasks 2–9).
pub mod back_to_live;
pub mod pause_resume;
pub mod restart;
pub mod resume;
pub mod seek_relative;
pub mod skip;
pub mod volume;

pub use back_to_live::{
    back_to_live_precheck, back_to_live_seek, BackToLivePrecheck, BackToLiveSeekOutcome,
};
pub use pause_resume::{spotify_pause_resume, SpotifyPauseResume, SpotifyPauseResumeFailure};
pub use restart::{restart, RestartOutcome};
pub use resume::{pause_other_provider, resume_provider, ResumeProviderOutcome};
pub use seek_relative::{best_effort_title, seek_relative, SeekRelativeOutcome};
pub use skip::{skip, SkipDirection, SkipOutcome};
pub use volume::{volume, volume_set, VolumeDelta, VolumeOutcome};

#[cfg(test)]
mod tests {
    use super::PlaybackOpsError;

    /// Guards the MCP envelope contract: exact prefix strings must not drift.
    /// See design.md Decision 3 and tasks.md task 10.1.
    #[test]
    fn error_display_strings_match_mcp_contract() {
        assert_eq!(
            PlaybackOpsError::SpotifyUnauthorised("token expired".to_string()).to_string(),
            "spotify_unauthorised: token expired"
        );
        assert_eq!(
            PlaybackOpsError::SpotifyNoActiveSession.to_string(),
            "spotify_no_active_session: no active playback session"
        );
        assert_eq!(
            PlaybackOpsError::SpotifyDeviceNotFound("device not found: kitchen-pi".to_string())
                .to_string(),
            "spotify_device_not_found: device not found: kitchen-pi"
        );
        assert_eq!(
            PlaybackOpsError::SpotifySkipFailed("429 rate limited".to_string()).to_string(),
            "spotify_skip_failed: 429 rate limited"
        );
        assert_eq!(
            PlaybackOpsError::SpotifyRestartFailed("500 internal".to_string()).to_string(),
            "spotify_restart_failed: 500 internal"
        );
        assert_eq!(
            PlaybackOpsError::ResolverSeekFailed("connection refused".to_string()).to_string(),
            "resolver_seek_failed: connection refused"
        );
        assert_eq!(
            PlaybackOpsError::ResolverVolumeFailed("timeout".to_string()).to_string(),
            "resolver_volume_failed: timeout"
        );
    }

    /// Task 11.1: anti-drift gate.
    ///
    /// Enforces the spec invariant ("Voice and MCP playback control share a
    /// single provider-routing implementation"): the four voice adapters and
    /// `http/playback.rs` must not reach past `playback_ops` to call
    /// `spotify_client.{next,previous,restart_track}` or
    /// `resolve::{seek,playback_state,schedule}` for the skip / restart /
    /// volume / back-to-live verbs.
    ///
    /// The check reads each file, drops everything from the first
    /// `#[cfg(test)]` marker (so test-only code is allowed to call the
    /// forbidden APIs for fixtures), and asserts the production region is
    /// free of the forbidden patterns.
    // spec: playback/provider-aware-verbs-route-through-playback-ops-not-direct-provider-calls
    // spec: playback/voice-skip-on-spotify-and-mcp-skip-on-spotify-produce-the-same-provider-call
    #[test]
    fn adapters_do_not_call_forbidden_provider_apis_directly() {
        use regex::Regex;
        use std::fs;
        use std::path::Path;

        // Paths are relative to the crate root (CARGO_MANIFEST_DIR).
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let files = [
            "src/skills/playback_control/skip.rs",
            "src/skills/playback_control/restart.rs",
            "src/skills/playback_control/volume.rs",
            "src/skills/playback_control/back_to_live.rs",
            "src/skills/playback_control/seek.rs",
            "src/http/playback/mod.rs",
        ];

        // Forbidden: direct provider calls that should only happen inside
        // `crate::playback_ops::*` after the refactor.
        let forbidden = Regex::new(
            r"spotify_client\.(?:next|previous|restart_track)|resolve::(?:seek|playback_state|schedule)\b",
        )
        .unwrap();

        for rel in files {
            let path = Path::new(manifest_dir).join(rel);
            let body = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));

            // Strip from the first `#[cfg(test)]` onwards — test code is allowed
            // to reach into the provider APIs for fixture construction.
            let production = match body.find("#[cfg(test)]") {
                Some(idx) => &body[..idx],
                None => &body[..],
            };

            let hits: Vec<(usize, &str)> = production
                .lines()
                .enumerate()
                .filter(|(_, line)| forbidden.is_match(line))
                .map(|(i, line)| (i + 1, line))
                .collect();

            assert!(
                hits.is_empty(),
                "{rel}: forbidden provider-API call(s) found outside #[cfg(test)] — \
                 they belong inside crate::playback_ops::* now:\n{}",
                hits.iter()
                    .map(|(n, l)| format!("  line {n}: {}", l.trim()))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
    }
}
