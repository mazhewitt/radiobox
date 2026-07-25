//! Spoken-failure mapping for the Spotify skill: `SpotifyError` →
//! `SkillFailure` (silent, with the spoken error already emitted), the
//! spoken-message constants, and the Ollama error classifier.
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use radiobox_voice::skill::{SkillFailure, SkillFailureKind};
use tracing::warn;

use super::OrchestratorContext;
use crate::confirmation::speak_error;
use crate::spotify::SpotifyError;

pub(super) async fn map_spotify_error_ctx(
    ctx: &OrchestratorContext,
    err: SpotifyError,
    query: &str,
) -> SkillFailure {
    match err {
        SpotifyError::Degraded { reason } => {
            warn!(target: "spotify", reason, "play_spotify failed: degraded");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_unauthorised",
                SPOTIFY_NOT_AUTHORISED,
            )
            .await
        }
        SpotifyError::NoResults { .. } => {
            let spoken = format!("I couldn't find anything for {} on Spotify.", query);
            speak_silent_failure_text(
                ctx,
                SkillFailureKind::UnknownEntity,
                "spotify_no_results",
                &spoken,
            )
            .await
        }
        SpotifyError::DeviceNotFound { .. } => {
            // Deliberate non-reclaim site: this arm is reached from a
            // `play_context` 404 (the device was just enumerated, then a play
            // call 404'd) — NOT the lookup-miss takeover case, which is
            // reclaimed+retried at the `Ok(None)` device-lookup branch in
            // `resolve_and_play`. Reclaiming here would risk a
            // reclaim→retry→404 loop; speak the terminal offline error. See the
            // scope note at the play_context call site.
            speak_silent_failure(
                ctx,
                SkillFailureKind::ResolveFailed,
                "spotify_device_not_found",
                SPOTIFY_SPEAKER_OFFLINE,
            )
            .await
        }
        SpotifyError::Unreachable(reason) => {
            warn!(target: "spotify", reason, "play_spotify failed: unreachable");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_unreachable",
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::TransferFailed { status, body } => {
            // Terminal arm — a user-initiated play routes TransferFailed
            // through drift recovery first (`recover_drifted_play`); this is
            // reached when recovery is unavailable or from non-recovering
            // callers. Same spoken error as `Unreachable` (its pre-split home).
            warn!(target: "spotify", status, body, "play_spotify failed: transfer 5xx");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_unreachable",
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::Rejected { status, body } => {
            warn!(target: "spotify", status, body, "play_spotify failed: 4xx");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_play_failed",
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::Validation(message) => {
            SkillFailure::new(SkillFailureKind::Validation, message).with_tool("play_spotify")
        }
        SpotifyError::NoActiveSession => {
            speak_silent_failure(
                ctx,
                SkillFailureKind::ResolveFailed,
                "spotify_no_active_session",
                SPOTIFY_SPEAKER_OFFLINE,
            )
            .await
        }
    }
}

pub(super) async fn speak_silent_failure(
    ctx: &OrchestratorContext,
    kind: SkillFailureKind,
    diagnostic: &'static str,
    spoken_text: &'static str,
) -> SkillFailure {
    speak_silent_failure_text(ctx, kind, diagnostic, spoken_text).await
}

pub(super) async fn speak_silent_failure_text(
    ctx: &OrchestratorContext,
    kind: SkillFailureKind,
    diagnostic: &str,
    spoken_text: &str,
) -> SkillFailure {
    let mut failure = SkillFailure::new(kind, diagnostic).with_tool("play_spotify");
    if let Some(diag) = speak_error(&ctx.state, spoken_text).await {
        if let Ok(value) = serde_json::to_value(&diag) {
            failure = failure.with_existing_error_tts(value);
        }
    }
    failure.silent()
}

pub(super) const SPOTIFY_NOT_AUTHORISED: &str = "Sorry, Spotify isn't authorised right now.";
pub(crate) const SPOTIFY_SPEAKER_OFFLINE: &str = "The kitchen speaker isn't online for Spotify.";
pub(super) const SPOTIFY_UNREACHABLE: &str = "Sorry, Spotify isn't reachable right now.";
pub(super) const SPOTIFY_PROMPT_FOR_TARGET: &str = "What would you like to play on Spotify?";
/// F10 bare-play resume confirmation — deliberately generic (not
/// track/context-specific) since music is the primary ack; this is a short
/// spoken cue that something is about to start.
pub(super) const SPOTIFY_RESUME_CONFIRMATION: &str = "Resuming Spotify.";
/// Episode selector resolved no playable episode (out-of-range ordinal,
/// nothing playing for a relative step, or no episode on/before a date).
pub(super) const SPOTIFY_EPISODE_NOT_FOUND: &str = "I couldn't find that episode.";
/// Date selection on a show whose episodes only report month/year
/// precision — we can't honour a by-day request.
pub(super) const SPOTIFY_EPISODE_COARSE_PRECISION: &str =
    "I can't pick an episode by day for that show.";

pub(super) fn classify_voice_error(err: &anyhow::Error) -> SkillFailureKind {
    use radiobox_voice::VoiceError;
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        match voice_error {
            VoiceError::OllamaUnreachable { .. } => SkillFailureKind::OllamaUnreachable,
            _ => SkillFailureKind::Internal,
        }
    } else {
        SkillFailureKind::Internal
    }
}
