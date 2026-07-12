//! Task 10.1: error-string preservation gate. Guards the MCP envelope
//! contract — every `PlaybackOpsError` variant maps through the single
//! `Err(err) => AppError::PlaybackFailed { message: err.to_string() }`
//! arm in each `dispatch_*_mcp` adapter, and the resulting message must
//! preserve the exact prefix strings downstream MCP clients depend on.
//!
//! This test exercises the conversion contract directly without going
//! through a full adapter call. The per-verb MCP test modules above
//! (`skip_mcp_tests`, `volume_mcp_tests`, `restart_mcp_tests`) cover the
//! end-to-end adapter pipeline for the variants reachable from each verb;
//! this test additionally covers `SpotifyDeviceNotFound` (currently
//! unreachable from any verb's Spotify path — `next`/`previous`/
//! `restart_track` all map 404 to `NoActiveSession` — but the variant
//! exists for future-proofing).
use crate::playback_ops::PlaybackOpsError;

use super::super::errors::AppError;

fn map(err: PlaybackOpsError) -> AppError {
    AppError::PlaybackFailed {
        tool: Some("playback_control".to_string()),
        message: err.to_string(),
    }
}

#[test]
fn every_variant_preserves_its_mcp_contract_prefix() {
    let cases: Vec<(PlaybackOpsError, &str)> = vec![
        (
            PlaybackOpsError::SpotifyUnauthorised("token expired".into()),
            "spotify_unauthorised: token expired",
        ),
        (
            PlaybackOpsError::SpotifyNoActiveSession,
            "spotify_no_active_session: no active playback session",
        ),
        (
            PlaybackOpsError::SpotifyDeviceNotFound("device not found: kitchen".into()),
            "spotify_device_not_found: device not found: kitchen",
        ),
        (
            PlaybackOpsError::SpotifySkipFailed("429 rate limited".into()),
            "spotify_skip_failed: 429 rate limited",
        ),
        (
            PlaybackOpsError::SpotifyRestartFailed("500 internal".into()),
            "spotify_restart_failed: 500 internal",
        ),
        (
            PlaybackOpsError::ResolverSeekFailed("connection refused".into()),
            "resolver_seek_failed: connection refused",
        ),
        (
            PlaybackOpsError::ResolverVolumeFailed("timeout".into()),
            "resolver_volume_failed: timeout",
        ),
    ];
    for (err, expected) in cases {
        let err_label = format!("{err:?}");
        match map(err) {
            AppError::PlaybackFailed { tool, message } => {
                assert_eq!(tool.as_deref(), Some("playback_control"));
                assert_eq!(
                    message, expected,
                    "MCP message must equal Display string for {err_label}"
                );
            }
            other => panic!("expected PlaybackFailed for {err_label}, got {other:?}"),
        }
    }
}
