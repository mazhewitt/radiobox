use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::ResolvedCommand;
use serde_json::json;

use crate::confirmation::speak_error;
use crate::skills::OrchestratorContext;
use crate::spotify::{Provider, SpotifyError};

/// Spoken confirmation for the degraded force-stop fallback. Distinct from a
/// normal (silent) stop and from the play-path "isn't authorised" error so the
/// user knows the command landed even though Spotify control is dead. See
/// `stop-speaker-when-spotify-degraded` D5.
const FORCE_STOP_CONFIRMATION: &str = "Stopping the speaker.";

/// Spotify branch of dispatch_playback. Maps pause/stop to Spotify's
/// pause, resume to resume. Errors map to spoken phrases per
/// `add-spotify-playback/design.md` D7.
///
/// When the Web API client is `Degraded` (refresh token revoked), a
/// user-initiated stop/pause falls back to the host force-stop trigger so the
/// kitchen speaker can still be silenced (`stop-speaker-when-spotify-degraded`).
/// Resume keeps the authorisation error — playback can't be (re)started on a
/// dead token.
pub(super) async fn dispatch_spotify_playback(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    request_action: PlaybackControlRequestAction,
    action_name: &'static str,
) -> Result<SkillOutcome, SkillFailure> {
    let is_stop_or_pause = matches!(
        request_action,
        PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop
    );

    // Pre-flight: a degraded client short-circuits before the pause/resume call
    // (every Web API call fails). For a user stop/pause, signal the host
    // force-stop trigger instead of returning the bare error; resume falls
    // through to the authorisation error.
    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
        if is_stop_or_pause {
            if let Some(outcome) = try_force_stop(ctx, resolved, via, action_name, &reason).await {
                return Ok(outcome);
            }
        }
        return Err(spotify_unauthorised_failure(ctx, &reason).await);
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
                    ctx.state.conversation.note_user_stopped().await;
                }
                PlaybackControlRequestAction::Resume => {
                    ctx.state
                        .conversation
                        .note_provider_playing(Provider::Spotify)
                        .await;
                }
                _ => {}
            }
            Ok(SkillOutcome {
                reply_text: None,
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
                follow_up: None,
            })
        }
        Err(err) => {
            tracing::warn!(
                target: "spotify",
                action = action_name,
                error = %err,
                "spotify playback_control failed",
            );
            // The user still asked to stop: a post-driftwatch auto-resume
            // must not bring the music back (the intent only records a
            // successful stop).
            if is_stop_or_pause {
                ctx.state.spotify_client.activity.note_failed_voice_pause();
            }
            // Defence in depth: the token can be revoked between the pre-flight
            // is_degraded() check and the pause() call. A user stop/pause that
            // races into `Degraded` here still gets the force-stop fallback.
            if is_stop_or_pause {
                if let SpotifyError::Degraded { reason } = &err {
                    if let Some(outcome) =
                        try_force_stop(ctx, resolved, via, action_name, reason).await
                    {
                        return Ok(outcome);
                    }
                }
            }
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

/// Signal the host force-stop trigger for a degraded user stop/pause. Returns a
/// success outcome carrying a spoken confirmation when the speaker is being
/// stopped (the sentinel was written, or a recent signal is still within its
/// cooldown), or `None` when the fallback is unavailable (kill-switch off or the
/// sentinel write failed) so the caller emits the existing authorisation error.
async fn try_force_stop(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    action_name: &'static str,
    reason: &str,
) -> Option<SkillOutcome> {
    let outcome = match ctx.state.forcestop.signal().await {
        Ok(outcome) => outcome,
        Err(e) => {
            tracing::warn!(
                target: "spotify",
                error = %e,
                "failed to write force-stop sentinel; falling back to authorisation error",
            );
            return None;
        }
    };
    if !outcome.stopping() {
        // Kill-switch off — no fallback, caller emits the authorisation error.
        return None;
    }
    tracing::info!(
        target: "spotify",
        reason = %reason,
        signal = ?outcome,
        "spotify degraded on user stop/pause — signalled host force-stop trigger",
    );
    // The speaker is being halted, so mark user-stopped to keep listen-window
    // state consistent with a normal stop.
    ctx.state.conversation.note_user_stopped().await;
    Some(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result: json!({
            "heard_text": resolved.heard_text,
            "action": action_name,
            "source": "spotify",
            "state": "stopped",
            "outcome": "degraded_force_stop",
        }),
        confirmation: Some(radiobox_voice::skill::Confirmation::text(
            FORCE_STOP_CONFIRMATION,
        )),
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
    })
}

/// The "Spotify isn't authorised" silent failure for a degraded client. Shared
/// by the pre-flight guard so the resume / no-fallback paths speak the same
/// error they always did.
async fn spotify_unauthorised_failure(ctx: &OrchestratorContext, reason: &str) -> SkillFailure {
    let mut failure = SkillFailure::new(
        SkillFailureKind::Internal,
        format!("spotify_unauthorised: {reason}"),
    )
    .with_tool("playback_control");
    if let Some(diag) = speak_error(&ctx.state, "Sorry, Spotify isn't authorised right now.").await
    {
        if let Ok(value) = serde_json::to_value(&diag) {
            failure = failure.with_existing_error_tts(value);
        }
    }
    failure.silent()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use radiobox_voice::skill::IntentVia;
    use radiobox_voice::PlaybackAction;

    use super::super::tests_common::{resolved, test_config};
    use super::dispatch_spotify_playback;
    use crate::config::Config;
    use crate::server::ServerState;
    use crate::skills::OrchestratorContext;
    use crate::spotify::Provider;
    use radiobox_common::tool_schemas::PlaybackControlRequestAction;

    /// Degraded Spotify client (test_config's token path doesn't exist) +
    /// current_provider = Spotify, with the force-stop kill-switch and sentinel
    /// path configurable.
    fn degraded_spotify_ctx(
        forcestop_enabled: bool,
        sentinel: std::path::PathBuf,
    ) -> OrchestratorContext {
        let cfg = Config {
            forcestop_enabled,
            forcestop_sentinel_path: sentinel,
            forcestop_cooldown_ms: 30_000,
            ..test_config()
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base)
            .unwrap_or_else(|_| panic!("no other Arc references at construction"));
        inner.playback.seed_provider_for_test(Provider::Spotify);
        OrchestratorContext::new(Arc::new(inner))
    }

    #[tokio::test]
    async fn degraded_user_stop_signals_force_stop_and_confirms() {
        let dir = tempfile::TempDir::new().unwrap();
        let sentinel = dir.path().join("reclaim/forcestop.request");
        let ctx = degraded_spotify_ctx(true, sentinel.clone());
        // Pre-condition: the client really is degraded.
        assert!(ctx.state.spotify_client.is_degraded().await.is_some());

        let cmd = resolved(PlaybackAction::Stop);
        let outcome = dispatch_spotify_playback(
            &ctx,
            &cmd,
            IntentVia::Regex,
            PlaybackControlRequestAction::Stop,
            "stop",
        )
        .await
        .expect("degraded user stop must succeed via the force-stop fallback");

        assert_eq!(outcome.result["outcome"], "degraded_force_stop");
        assert_eq!(outcome.result["state"], "stopped");
        assert!(
            outcome.confirmation.is_some(),
            "degraded stop must speak a confirmation"
        );
        assert!(
            sentinel.exists(),
            "the force-stop sentinel must be written for the host trigger"
        );
    }

    #[tokio::test]
    async fn degraded_resume_keeps_authorisation_error_without_signalling() {
        let dir = tempfile::TempDir::new().unwrap();
        let sentinel = dir.path().join("reclaim/forcestop.request");
        let ctx = degraded_spotify_ctx(true, sentinel.clone());

        let cmd = resolved(PlaybackAction::Resume);
        let err = dispatch_spotify_playback(
            &ctx,
            &cmd,
            IntentVia::Regex,
            PlaybackControlRequestAction::Resume,
            "resume",
        )
        .await
        .expect_err("resume cannot be served on a dead token");

        assert!(
            err.message.contains("spotify_unauthorised"),
            "resume must keep the authorisation error, got {:?}",
            err.message
        );
        assert!(
            !sentinel.exists(),
            "resume must NOT signal the force-stop trigger"
        );
    }

    #[tokio::test]
    async fn degraded_stop_with_kill_switch_off_falls_through_to_error() {
        let dir = tempfile::TempDir::new().unwrap();
        let sentinel = dir.path().join("reclaim/forcestop.request");
        let ctx = degraded_spotify_ctx(false, sentinel.clone());

        let cmd = resolved(PlaybackAction::Stop);
        let err = dispatch_spotify_playback(
            &ctx,
            &cmd,
            IntentVia::Regex,
            PlaybackControlRequestAction::Stop,
            "stop",
        )
        .await
        .expect_err("with the kill-switch off, a degraded stop keeps the error");

        assert!(err.message.contains("spotify_unauthorised"));
        assert!(
            !sentinel.exists(),
            "disabled force-stop must not write the sentinel"
        );
    }
}
