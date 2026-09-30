//! What a successful voice seek (`seek_relative`, `back_to_live`, `restart`)
//! does after the seek lands: it ends with the content playing, whether or not
//! the wake or the user paused it first and whether or not the seek swapped
//! streams (the resolver keeps a paused session paused across a swap). Voice
//! only: the MCP adapter shares `playback_ops` and does not resume.

use crate::skills::OrchestratorContext;
use crate::spotify::Provider;

/// Record that `provider` is playing, then resume the current provider through
/// the same provider-aware path the end of a listen window uses
/// (`attempt_implicit_unpause`: the Spotify Web API resume for Spotify, the
/// resolver's `/unpause` otherwise). Recording first means a listen window
/// open around the seek no longer owes a resume, so the turn resumes once.
/// A turn superseded by a barge-in wake records and resumes nothing: the new
/// wake paused playback for its capture, and its window owes the resume
/// (`note_seek_playing`). A failed resume is logged inside
/// `attempt_implicit_unpause`; it does not fail the turn.
pub(super) async fn resume_after_seek(ctx: &OrchestratorContext, provider: Provider) {
    let turn_epoch = crate::conversation::current_turn_epoch();
    if !ctx
        .state
        .conversation
        .note_seek_playing(provider, turn_epoch)
        .await
    {
        tracing::info!(
            turn_epoch,
            "seek resume skipped; a barge-in wake superseded this turn"
        );
        return;
    }
    crate::http::attempt_implicit_unpause(&ctx.state).await;
}
