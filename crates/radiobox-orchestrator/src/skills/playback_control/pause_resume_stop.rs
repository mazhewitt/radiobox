use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::ResolvedCommand;
use serde_json::json;

use crate::confirmation::speak_error;
use crate::skills::OrchestratorContext;
use crate::spotify::{Provider, SpotifyError};

/// Spotify branch of dispatch_playback. Maps pause/stop to Spotify's
/// pause, resume to resume. Errors map to spoken phrases per
/// `add-spotify-playback/design.md` D7.
pub(super) async fn dispatch_spotify_playback(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    request_action: PlaybackControlRequestAction,
    action_name: &'static str,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
        let mut failure = SkillFailure::new(
            SkillFailureKind::Internal,
            format!("spotify_unauthorised: {reason}"),
        )
        .with_tool("playback_control");
        if let Some(diag) =
            speak_error(&ctx.state, "Sorry, Spotify isn't authorised right now.").await
        {
            if let Ok(value) = serde_json::to_value(&diag) {
                failure = failure.with_existing_error_tts(value);
            }
        }
        return Err(failure.silent());
    }

    // dispatch_spotify_playback is only reached for Pause/Stop/Resume;
    // Next/Previous are handled upstream by dispatch_skip.
    let result = match request_action {
        PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop => {
            ctx.state.spotify_client.pause().await
        }
        PlaybackControlRequestAction::Resume => ctx.state.spotify_client.resume().await,
        other => {
            // This arm is unreachable at runtime: dispatch_playback routes
            // Next/Previous via dispatch_skip, Restart via dispatch_restart, and
            // VolumeUp/VolumeDown via dispatch_volume — all before reaching here.
            // Only Pause/Stop/Resume arrive at dispatch_spotify_playback. The arm
            // exists only because PlaybackControlRequestAction has more variants
            // than the compiler can verify are excluded by the caller.
            tracing::warn!(
                target: "spotify",
                action = ?other,
                "dispatch_spotify_playback reached unexpectedly for non-pause/resume action",
            );
            unreachable!(
                "dispatch_spotify_playback called with {other:?}; caller must pre-filter non-pause/resume actions"
            )
        }
    };

    match result {
        Ok(()) => {
            match request_action {
                PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop => {
                    ctx.state.listen_window.note_user_stopped().await;
                }
                PlaybackControlRequestAction::Resume => {
                    ctx.state
                        .listen_window
                        .note_provider_playing(Provider::Spotify)
                        .await;
                }
                _ => {}
            }
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "heard_text": resolved.heard_text,
                    "action": action_name,
                    "source": "spotify",
                    "state": match request_action {
                        PlaybackControlRequestAction::Resume => "playing",
                        _ => "paused",
                    },
                }),
                confirmation: None,
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
            })
        }
        Err(err) => {
            tracing::warn!(
                target: "spotify",
                action = action_name,
                error = %err,
                "spotify playback_control failed",
            );
            let (spoken, kind, diagnostic): (&str, SkillFailureKind, &str) = match &err {
                SpotifyError::Degraded { .. } => (
                    "Sorry, Spotify isn't authorised right now.",
                    SkillFailureKind::Internal,
                    "spotify_unauthorised",
                ),
                SpotifyError::DeviceNotFound { .. } => (
                    "The kitchen speaker isn't online for Spotify.",
                    SkillFailureKind::ResolveFailed,
                    "spotify_device_not_found",
                ),
                SpotifyError::Unreachable(_) => (
                    "Sorry, Spotify isn't reachable right now.",
                    SkillFailureKind::Internal,
                    "spotify_unreachable",
                ),
                _ => (
                    "Sorry, Spotify isn't reachable right now.",
                    SkillFailureKind::Internal,
                    "spotify_play_failed",
                ),
            };
            let mut failure = SkillFailure::new(kind, format!("{diagnostic}: {err}"))
                .with_tool("playback_control");
            // Stop is the user saying "I'm done" — silence the error
            // TTS to avoid jarring the user (same rationale as the
            // mpv-stop branch above).
            if matches!(request_action, PlaybackControlRequestAction::Stop) {
                failure.speak_error_on_failure = false;
            } else if let Some(diag) = speak_error(&ctx.state, spoken).await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
    }
}
