use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::{PlaybackAction, ResolvedCommand};
use serde_json::json;

use crate::confirmation::speak_error;
use crate::playback_ops::{skip as playback_skip, PlaybackOpsError, SkipDirection, SkipOutcome};
use crate::skills::OrchestratorContext;
use crate::spotify::Provider;

/// Thin adapter — maps a Next/Previous `PlaybackAction` to a `SkipDirection`,
/// calls `playback_ops::skip`, then wraps `SkipOutcome` / `PlaybackOpsError`
/// into the `SkillOutcome` / `SkillFailure` shapes expected by the voice path.
///
/// No `current_provider` branch, no `spotify_client.*` call.
pub(super) async fn dispatch_skip(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    action: PlaybackAction,
    action_name: &'static str,
) -> Result<SkillOutcome, SkillFailure> {
    let direction = match action {
        PlaybackAction::Next => SkipDirection::Next,
        PlaybackAction::Previous => SkipDirection::Previous,
        _ => unreachable!("dispatch_skip called with non-skip action: {action:?}"),
    };

    match playback_skip(&ctx.state, direction).await {
        Ok(SkipOutcome::SpotifyOk) => {
            // Skip implicitly resumes — the new track plays, even after a
            // "stop". The wake paused Spotify for the mic and the Web API's
            // `next`/`previous` does not resume a paused device, so record
            // Playing and resume now, the way a voice seek does (gated on
            // the turn's epoch: a turn a newer wake superseded resumes
            // nothing, and the window-end owes no second resume).
            super::seek_resume::resume_after_seek(ctx, Provider::Spotify).await;
            Ok(SkillOutcome {
                reply_text: None,
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": action_name,
                    "provider": "spotify",
                }),
                // Silent — the new track starting IS the confirmation
                // (per add-spotify-playback design.md D3).
                confirmation: None,
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
                follow_up: None,
            })
        }
        Ok(SkipOutcome::BbcNotSupported) => {
            // BBC live radio has no skip concept — return a graceful
            // refusal with a spoken explanation.
            Ok(SkillOutcome {
                reply_text: None,
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": action_name,
                    "status": "not_supported_for_provider",
                    "provider": "bbc",
                }),
                confirmation: Some(radiobox_voice::skill::Confirmation::text(
                    "there's nothing to skip on the radio",
                )),
                activation_args: crate::skills::shared::activation_args_for(resolved),
                // We refused the skip but /listening/start paused the radio
                // for the mic. Resume so the user doesn't hear silence.
                attributed_skill: Some("playback-control"),
                follow_up: None,
            })
        }
        Err(PlaybackOpsError::SpotifyUnauthorised(reason)) => {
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
            Err(failure.silent())
        }
        Err(PlaybackOpsError::SpotifyNoActiveSession) => {
            let spoken = "nothing's playing on Spotify";
            let mut failure = SkillFailure::new(
                SkillFailureKind::ResolveFailed,
                "spotify_no_active_session: no active playback session".to_string(),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, spoken).await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
        Err(PlaybackOpsError::SpotifyDeviceNotFound(detail)) => {
            let spoken = "Sorry, Spotify isn't reachable right now.";
            let mut failure = SkillFailure::new(
                SkillFailureKind::ResolveFailed,
                format!("spotify_device_not_found: {detail}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, spoken).await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
        Err(PlaybackOpsError::SpotifySkipFailed(detail)) => {
            let spoken = "Sorry, Spotify isn't reachable right now.";
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("spotify_skip_failed: {detail}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, spoken).await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
        Err(
            err @ (PlaybackOpsError::SpotifyRestartFailed(_)
            | PlaybackOpsError::ResolverSeekFailed(_)
            | PlaybackOpsError::ResolverVolumeFailed(_)),
        ) => {
            unreachable!("skip cannot produce {err:?}")
        }
    }
}

#[cfg(test)]
mod tests {
    use radiobox_voice::skill::IntentVia;
    use radiobox_voice::PlaybackAction;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::dispatch_playback;
    use super::super::tests_common::{bbc_ctx, resolved, spotify_ctx};

    /// BBC provider → graceful refusal envelope with spoken "skip" text.
    #[tokio::test]
    async fn bbc_next_returns_graceful_refusal() {
        let ctx = bbc_ctx();
        let cmd = resolved(PlaybackAction::Next);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("should succeed");

        assert_eq!(outcome.result["action"], "next");
        assert_eq!(outcome.result["status"], "not_supported_for_provider");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.tool.as_deref(), Some("playback_control"));
        assert_eq!(outcome.attributed_skill, Some("playback-control"));

        // Spoken refusal — must not be silent.
        let conf = outcome
            .confirmation
            .expect("refusal must have confirmation TTS");
        assert!(
            conf.text.contains("skip"),
            "confirmation should mention 'skip': {}",
            conf.text
        );
    }

    /// BBC + Previous → action_name propagates as "previous" and refusal still fires.
    /// Distinct from the Next case because the adapter passes `action_name` through;
    /// without this test the Previous arm of `dispatch_skip` has no coverage.
    #[tokio::test]
    async fn bbc_previous_returns_graceful_refusal() {
        let ctx = bbc_ctx();
        let cmd = resolved(PlaybackAction::Previous);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("should succeed");

        assert_eq!(outcome.result["action"], "previous");
        assert_eq!(outcome.result["status"], "not_supported_for_provider");
        assert_eq!(outcome.result["provider"], "bbc");
        assert!(
            outcome.confirmation.is_some(),
            "Previous on BBC must still fire the spoken refusal"
        );
    }

    /// Spotify OK → silent success envelope.
    // spec: playback/voice-skip-on-spotify-and-mcp-skip-on-spotify-produce-the-same-provider-call
    // spec: playback/next-while-current-provider-is-spotify-hits-spotify-web-api
    #[tokio::test]
    async fn spotify_next_success_returns_silent_envelope() {
        let dir = tempfile::TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .and(query_param("device_id", "dev-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let ctx = spotify_ctx(&dir, &accounts, &api).await;
        let cmd = resolved(PlaybackAction::Next);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("should succeed");

        assert_eq!(outcome.result["action"], "next");
        assert_eq!(outcome.result["provider"], "spotify");
        assert_eq!(outcome.tool.as_deref(), Some("playback_control"));
        assert_eq!(outcome.attributed_skill, Some("playback-control"));
        // Silent — the new track starting IS the confirmation (per D3).
        assert!(
            outcome.confirmation.is_none(),
            "Spotify next success must have no TTS confirmation"
        );
    }

    /// SpotifyNoActiveSession → failure with "nothing's playing on Spotify" spoken.
    #[tokio::test]
    async fn spotify_next_no_active_session_returns_failure() {
        let dir = tempfile::TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // 404 on next → SpotifyError::NoActiveSession in the Spotify client.
        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let ctx = spotify_ctx(&dir, &accounts, &api).await;
        let cmd = resolved(PlaybackAction::Next);
        let failure = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect_err("NoActiveSession should produce a failure");

        assert!(
            failure.message.contains("spotify_no_active_session"),
            "failure message should contain prefix: {}",
            failure.message
        );
    }
}
