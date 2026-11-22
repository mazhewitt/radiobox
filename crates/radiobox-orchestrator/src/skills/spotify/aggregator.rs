//! Aggregator-path Spotify dispatch — the ASR-degraded safety net that
//! reaches Spotify from the union tool list without a live `SpotifySkill`
//! instance.
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use tracing::warn;

use super::failure::{speak_silent_failure, SPOTIFY_NOT_AUTHORISED};
use super::play::resolve_and_play;
use super::OrchestratorContext;
use crate::spotify::StructuredQuery;

/// Aggregator-path Spotify dispatch. Used by [`dispatch_resolved`] when
/// the LLM picks `play_spotify` from the union (i.e. the ASR-degraded
/// safety net path). Mirrors [`SpotifySkill::play_spotify_handler`] but
/// reads its dependencies from `ctx.state` so it doesn't need a live
/// `SpotifySkill` instance.
///
/// [`dispatch_resolved`]: crate::skills::llm_fallthrough::dispatch_resolved
/// [`SpotifySkill::play_spotify_handler`]: super::SpotifySkill::play_spotify_handler
pub(crate) async fn dispatch_play_spotify(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let q = match &resolved.playable {
        ResolvedPlayable::PlaySpotify {
            track,
            album,
            artist,
            playlist,
            show,
            genre,
            year,
            episode,
            query,
        } => StructuredQuery {
            track: track.clone(),
            album: album.clone(),
            artist: artist.clone(),
            playlist: playlist.clone(),
            show: show.clone(),
            genre: genre.clone(),
            year: year.clone(),
            episode: episode.clone(),
            query: query.clone(),
        },
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_play_spotify called with non-spotify playable: {other:?}"),
            )
            .with_tool("play_spotify"));
        }
    };

    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
        warn!(target: "spotify", reason, "aggregator play_spotify aborted — client degraded");
        return Err(speak_silent_failure(
            ctx,
            SkillFailureKind::SpotifyUnauthorised,
            "spotify_unauthorised",
            SPOTIFY_NOT_AUTHORISED,
        )
        .await);
    }

    resolve_and_play(
        ctx,
        &ctx.state.spotify_client,
        &ctx.state.playback,
        q,
        &resolved.heard_text,
        via,
    )
    .await
}
