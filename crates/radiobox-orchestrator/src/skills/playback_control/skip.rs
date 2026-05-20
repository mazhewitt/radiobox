use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::{PlaybackAction, ResolvedCommand};
use serde_json::json;

use crate::confirmation::speak_error;
use crate::skills::OrchestratorContext;
use crate::spotify::{Provider, SpotifyError};

/// Provider-aware dispatch for Next and Previous actions.
///
/// - Spotify: calls `SpotifyClient::next()` / `previous()`. Success is
///   silent (the new track IS the confirmation, per design D3). On
///   `SpotifyError::NoActiveSession`, returns a spoken refusal.
/// - BBC: live radio has no track concept. Returns a graceful ok:true
///   envelope with a spoken "there's nothing to skip on the radio".
pub(super) async fn dispatch_skip(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    action: PlaybackAction,
    action_name: &'static str,
    provider: Provider,
) -> Result<SkillOutcome, SkillFailure> {
    match provider {
        Provider::Bbc => {
            // BBC live radio has no skip concept — return a graceful
            // refusal with a spoken explanation.
            Ok(SkillOutcome {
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
            })
        }
        Provider::Spotify => {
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

            let api_result = match action {
                PlaybackAction::Next => ctx.state.spotify_client.next().await,
                PlaybackAction::Previous => ctx.state.spotify_client.previous().await,
                _ => unreachable!(),
            };

            match api_result {
                Ok(()) => {
                    // Skip implicitly resumes — the new track plays. Clear
                    // any UserStopped from a prior stop and mark Playing.
                    crate::playback_intent::enter_playing(&ctx.state, Provider::Spotify).await;
                    Ok(SkillOutcome {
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
                        // /listening/start paused Spotify for the mic;
                        // Spotify's `next` does not auto-resume on a paused
                        // device. The state transition above makes
                        // end_listen route the resume correctly.
                        attributed_skill: Some("playback-control"),
                    })
                }
                Err(SpotifyError::NoActiveSession) => {
                    let spoken = "nothing's playing on Spotify";
                    let mut failure = SkillFailure::new(
                        SkillFailureKind::ResolveFailed,
                        format!("spotify_no_active_session: no active playback session"),
                    )
                    .with_tool("playback_control");
                    if let Some(diag) = speak_error(&ctx.state, spoken).await {
                        if let Ok(value) = serde_json::to_value(&diag) {
                            failure = failure.with_existing_error_tts(value);
                        }
                    }
                    Err(failure.silent())
                }
                Err(err) => {
                    tracing::warn!(
                        target: "spotify",
                        action = action_name,
                        error = %err,
                        "spotify skip failed",
                    );
                    let spoken = "Sorry, Spotify isn't reachable right now.";
                    let (kind, diagnostic) = match &err {
                        SpotifyError::Degraded { .. } => (
                            SkillFailureKind::Internal,
                            "spotify_unauthorised",
                        ),
                        SpotifyError::DeviceNotFound { .. } => (
                            SkillFailureKind::ResolveFailed,
                            "spotify_device_not_found",
                        ),
                        _ => (SkillFailureKind::Internal, "spotify_skip_failed"),
                    };
                    let mut failure =
                        SkillFailure::new(kind, format!("{diagnostic}: {err}"))
                            .with_tool("playback_control");
                    if let Some(diag) = speak_error(&ctx.state, spoken).await {
                        if let Ok(value) = serde_json::to_value(&diag) {
                            failure = failure.with_existing_error_tts(value);
                        }
                    }
                    Err(failure.silent())
                }
            }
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

    #[tokio::test]
    async fn bbc_next_returns_graceful_refusal() {
        let ctx = bbc_ctx();
        let cmd = resolved(PlaybackAction::Next);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("should succeed");

        // ok:true envelope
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
        // Spoken refusal present.
        assert!(outcome.confirmation.is_some());
    }

    #[tokio::test]
    async fn spotify_next_success_returns_silent_envelope() {
        let dir = tempfile::TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // Mock the next endpoint returning 204 No Content.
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

        // Success envelope: ok:true, action: "next", provider: "spotify"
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

    #[tokio::test]
    async fn spotify_next_no_active_session_returns_error_with_spoken_phrase() {
        let dir = tempfile::TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // next endpoint returns 404 → NoActiveSession.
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

        // The spoken phrase should mention "Spotify" and "playing".
        assert!(
            failure.message.contains("spotify_no_active_session")
                || failure.message.contains("NoActiveSession")
                || failure.message.contains("no active"),
            "failure message should identify no-session cause: {}",
            failure.message
        );
    }
}
