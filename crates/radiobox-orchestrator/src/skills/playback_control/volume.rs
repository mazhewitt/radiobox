use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::{PlaybackAction, ResolvedCommand};
use serde_json::json;

use crate::confirmation::speak_error;
use crate::playback_ops::{volume as playback_volume, PlaybackOpsError, VolumeOutcome};
use crate::skills::OrchestratorContext;
use crate::spotify::Provider;

use super::playback_action_name;

/// Volume dispatch for both providers via the host ALSA mixer.
///
/// POSTs `{ delta_percent: ±10 }` to resolver `/volume/host`. The envelope
/// reports `provider` from `current_provider` so callers can still see which
/// content was playing when the command fired, but the underlying mixer call
/// is identical for Spotify and BBC. Silent — the audible level change is the
/// confirmation. See [design.md §D9](../../../../openspec/changes/playback-control-skip-volume/design.md).
pub(super) async fn dispatch_volume(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    action: PlaybackAction,
) -> Result<SkillOutcome, SkillFailure> {
    let action_name = playback_action_name(action);
    let delta: i32 = if action == PlaybackAction::VolumeUp {
        10
    } else {
        -10
    };
    // Read current_provider for envelope labeling only — not for routing.
    // Both providers route identically to the host ALSA mixer (§D9).
    let provider = *ctx.state.current_provider.read().await;
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };

    match playback_volume(&ctx.state, delta).await {
        Ok(VolumeOutcome {
            volume_percent,
            clamped,
        }) => Ok(SkillOutcome {
            via,
            tool: Some("playback_control".to_string()),
            result: json!({
                "action": action_name,
                "provider": provider_name,
                "volume_percent": volume_percent,
                "clamped": clamped,
            }),
            confirmation: None,
            activation_args: crate::skills::shared::activation_args_for(resolved),
            attributed_skill: Some("playback-control"),
        }),
        Err(PlaybackOpsError::ResolverVolumeFailed(detail)) => {
            tracing::warn!(target: "playback_control", error = %detail, action = action_name, "host_volume failed");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_volume_failed: {detail}"),
            )
            .with_tool("playback_control");
            if let Some(diag) =
                speak_error(&ctx.state, "Sorry, I couldn't adjust the volume.").await
            {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
        Err(
            err @ (PlaybackOpsError::SpotifyUnauthorised(_)
            | PlaybackOpsError::SpotifyNoActiveSession
            | PlaybackOpsError::SpotifyDeviceNotFound(_)
            | PlaybackOpsError::SpotifySkipFailed(_)
            | PlaybackOpsError::SpotifyRestartFailed(_)
            | PlaybackOpsError::ResolverSeekFailed(_)),
        ) => {
            unreachable!("volume cannot produce {err:?}")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use radiobox_voice::skill::IntentVia;
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::Config;
    use crate::server::ServerState;
    use crate::skills::OrchestratorContext;
    use crate::spotify::{Provider, SpotifyClient};

    use super::super::dispatch_playback;
    use super::super::tests_common::{
        bbc_ctx_with_resolver, config_with_resolver, volume_up_resolved,
    };

    /// Per §D9: volume_up with current_provider=Spotify must POST to the
    /// resolver `/volume/host` and must NOT call any Spotify Web API
    /// endpoint. Envelope reports `provider: "spotify"` so the caller
    /// can still see which content was playing, but volume_percent
    /// comes from the host ALSA mixer (resolver response).
    ///
    /// The negative-assertion strength comes from mounting `.expect(0)`
    /// mocks on the legacy Spotify volume endpoints (`PUT /v1/me/player/volume`
    /// and `GET /v1/me/player`) backed by an authorised client. If a future
    /// change re-introduces a Spotify API call for volume, wiremock will
    /// fail the test on shutdown.
    #[tokio::test]
    async fn spotify_volume_up_posts_to_volume_host_not_spotify_api() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        let resolver = MockServer::start().await;

        // Resolver receives the host-volume call (the only legitimate path).
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 60,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        // The Spotify API must NOT be called for either the read or the write.
        // expect(0) makes a stray call fail the test on shutdown.
        Mock::given(method("GET"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&api)
            .await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/volume"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&api)
            .await;

        // Mirror spotify_ctx but with a real resolver URL so the host_volume
        // call lands on our wiremock instead of test_config()'s loopback port.
        let token_path = dir.path().join("spotify-token.json");
        std::fs::write(
            &token_path,
            serde_json::to_string(&serde_json::json!({
                "refresh_token": "RT",
                "client_id": "test_client_id",
                "obtained_at": 0u64,
                "scopes": "user-modify-playback-state",
            }))
            .unwrap(),
        )
        .unwrap();
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT",
                "refresh_token": "RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let spotify_client = Arc::new(
            SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
        );
        let cfg = Config {
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-dispatch-test-no-token.json",
            ),
            listen_watchdog_ms: 20_000,
            ..config_with_resolver(resolver.uri())
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base)
            .unwrap_or_else(|_| panic!("no other Arc references at this point"));
        inner.spotify_client = spotify_client;
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        let ctx = OrchestratorContext::new(Arc::new(inner));

        let cmd = volume_up_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("Spotify volume up via /volume/host should succeed");

        assert_eq!(outcome.result["action"], "volume_up");
        assert_eq!(outcome.result["provider"], "spotify");
        assert_eq!(outcome.result["volume_percent"], 60u64);
        assert_eq!(outcome.result["clamped"], false);
        assert!(
            outcome.confirmation.is_none(),
            "volume success must be silent"
        );
        // Wiremock's `.expect(0)` on the Spotify endpoints is verified
        // when `api` is dropped at end of scope.
    }

    #[tokio::test]
    async fn bbc_volume_up_posts_to_volume_host() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 50,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = volume_up_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("BBC volume up should succeed");

        assert_eq!(outcome.result["action"], "volume_up");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.result["volume_percent"], 50u64);
        assert_eq!(outcome.result["clamped"], false);
        assert!(
            outcome.confirmation.is_none(),
            "BBC volume success must be silent"
        );
    }

    #[tokio::test]
    async fn bbc_volume_up_clamped_surfaces_clamped_true() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 100,
                "clamped": true,
            })))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = volume_up_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("BBC volume up clamped should succeed");

        assert_eq!(outcome.result["clamped"], true);
        assert_eq!(outcome.result["volume_percent"], 100u64);
    }
}
