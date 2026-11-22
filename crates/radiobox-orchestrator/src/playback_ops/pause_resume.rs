//! Spotify branch of pause / stop / resume, shared by the voice skill
//! (`skills/playback_control/pause_resume_stop.rs`) and the MCP handler
//! (`http/playback::execute_playback_control`). Spotify has no stop distinct
//! from pause, so both map to `PUT /v1/me/player/pause`; resume is
//! `PUT /v1/me/player/play` with no body. Speech, the degraded force-stop
//! fallback and envelope shaping stay in the adapters.

use std::sync::Arc;

use crate::server::ServerState;
use crate::spotify::{Provider, SpotifyError};

/// Which Spotify player call to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotifyPauseResume {
    /// pause and stop.
    Pause,
    Resume,
}

/// Why the Spotify pause / resume did not succeed.
#[derive(Debug)]
pub enum SpotifyPauseResumeFailure {
    /// Pre-flight: the client was already degraded; no API call was made.
    Degraded(String),
    /// The Web API call itself failed.
    Call(SpotifyError),
}

/// Pause or resume the Spotify session. On success records the conversation
/// note (user stopped / Spotify playing). Never touches `current_provider`.
pub async fn spotify_pause_resume(
    state: &Arc<ServerState>,
    op: SpotifyPauseResume,
) -> Result<(), SpotifyPauseResumeFailure> {
    if let Some(reason) = state.spotify_client.is_degraded().await {
        return Err(SpotifyPauseResumeFailure::Degraded(reason));
    }
    let result = match op {
        SpotifyPauseResume::Pause => state.spotify_client.pause().await,
        SpotifyPauseResume::Resume => state.spotify_client.resume().await,
    };
    result.map_err(SpotifyPauseResumeFailure::Call)?;
    match op {
        SpotifyPauseResume::Pause => state.conversation.note_user_stopped().await,
        SpotifyPauseResume::Resume => {
            state
                .conversation
                .note_provider_playing(Provider::Spotify)
                .await
        }
    }
    Ok(())
}
