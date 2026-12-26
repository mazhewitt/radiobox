//! Say so when Spotify refuses to serve tracks
//! (`.scratch/spotify-key-refusal-announcement`).
//!
//! When Spotify refuses librespot the audio keys, every track is skipped in
//! silence while the device, the session and `/health` all look fine. librespot
//! sends no player event for a refused track, so only its journal shows it: the
//! host driftwatch counts refusals there and POSTs
//! `{"event":"keys_refused","cause":"driftwatch"}` to `/spotify/event`,
//! again every 10 minutes while the refusals last.

use std::sync::Arc;

use crate::conversation::PlaybackIntent;
use crate::server::ServerState;

use super::autoresume::defer_for_listen_window;
use super::Provider;

pub const KEYS_REFUSED_TEXT: &str = "Sorry, Spotify is refusing to play anything right now.";

tokio::task_local! {
    /// Set while the announcement is spoken; see [`announcing`].
    static ANNOUNCING: ();
}

/// Whether this task is announcing a refusal. The intent then still says
/// `Playing` although the refused tracks were silent, so the speaker may be
/// asleep and "playing" must not suppress the warm-up lead-in.
pub fn announcing() -> bool {
    ANNOUNCING.try_with(|_| ()).is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalOutcome {
    Spoken,
    SpeechFailed,
    Skipped(&'static str),
}

/// Announce that Spotify is refusing tracks, after any open listen window.
pub async fn announce_refusal(state: &Arc<ServerState>) -> RefusalOutcome {
    let outcome = attempt(state).await;
    match outcome {
        RefusalOutcome::Spoken => {
            tracing::warn!(target: "spotify", "Spotify is refusing audio keys; announced")
        }
        RefusalOutcome::SpeechFailed => {
            tracing::warn!(target: "spotify", "Spotify is refusing audio keys; announcement failed")
        }
        RefusalOutcome::Skipped(reason) => {
            tracing::warn!(target: "spotify", reason, "Spotify is refusing audio keys; not announced")
        }
    }
    outcome
}

async fn attempt(state: &Arc<ServerState>) -> RefusalOutcome {
    // The signal itself proves librespot is trying to play, so the playback
    // state is not consulted: for Spotify started in the app it is stale,
    // because no `playing` event ever came. A voice turn that we waited for is
    // different: it may have just stopped Spotify or chosen something else.
    if state.conversation.current().await.is_some() {
        if let Err(reason) = defer_for_listen_window(state).await {
            return RefusalOutcome::Skipped(reason);
        }
        if state.conversation.intent().await == PlaybackIntent::UserStopped {
            return RefusalOutcome::Skipped("user_stopped");
        }
        if state.playback.current_provider().await != Provider::Spotify {
            return RefusalOutcome::Skipped("provider_not_spotify");
        }
    }
    // Unprompted speech: open the A10's gate and ask for a warm-up lead-in, as
    // `/say` does.
    let _ = crate::a10_gate::spawn_a10_gate_nudge(&state.eq_config);
    let speak = crate::confirmation::speak_error(state, KEYS_REFUSED_TEXT);
    let spoken = ANNOUNCING
        .scope((), crate::conversation::with_warmup_eligible(speak))
        .await;
    match spoken {
        Some(tts) if tts.success => RefusalOutcome::Spoken,
        _ => RefusalOutcome::SpeechFailed,
    }
}

#[cfg(test)]
#[path = "refusal_tests.rs"]
mod tests;
