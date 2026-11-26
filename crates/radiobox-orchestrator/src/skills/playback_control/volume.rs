use radiobox_voice::skill::{
    Confirmation, IntentVia, SkillFailure, SkillFailureKind, SkillOutcome,
};
use radiobox_voice::{PlaybackAction, ResolvedCommand};
use serde_json::json;

use crate::confirmation::speak_error;
use crate::playback_ops::{
    volume as playback_volume, volume_set as playback_volume_set, PlaybackOpsError, VolumeOutcome,
};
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
    let provider = ctx.state.playback.current_provider().await;
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };

    match playback_volume(&ctx.state, delta).await {
        Ok(VolumeOutcome {
            volume_percent,
            clamped,
        }) => Ok(SkillOutcome {
            reply_text: None,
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
            follow_up: None,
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

/// Volume-set dispatch for both providers via the host ALSA mixer.
///
/// Validates `level <= 10`; out-of-range returns a graceful refusal envelope
/// with a spoken "volume goes from zero to ten" explanation. In-range computes
/// `percent = level * 10` and POSTs `{ absolute_percent: percent }` to resolver
/// `/volume/host`. Silent on success — the audible change is the confirmation.
pub(super) async fn dispatch_volume_set(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    level: u8,
) -> Result<SkillOutcome, SkillFailure> {
    if level > 10 {
        return Ok(SkillOutcome {
            reply_text: None,
            via,
            tool: Some("playback_control".to_string()),
            result: json!({
                "action": "volume_set",
                "status": "level_out_of_range",
            }),
            confirmation: Some(Confirmation::text("volume goes from zero to ten")),
            activation_args: crate::skills::shared::activation_args_for(resolved),
            attributed_skill: Some("playback-control"),
            follow_up: None,
        });
    }

    let percent = level * 10;
    let provider = ctx.state.playback.current_provider().await;
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };

    match playback_volume_set(&ctx.state, percent).await {
        Ok(VolumeOutcome {
            volume_percent,
            clamped,
        }) => Ok(SkillOutcome {
            reply_text: None,
            via,
            tool: Some("playback_control".to_string()),
            result: json!({
                "action": "volume_set",
                "provider": provider_name,
                "level": level,
                "volume_percent": volume_percent,
                "clamped": clamped,
            }),
            confirmation: None,
            activation_args: crate::skills::shared::activation_args_for(resolved),
            attributed_skill: Some("playback-control"),
            follow_up: None,
        }),
        Err(PlaybackOpsError::ResolverVolumeFailed(detail)) => {
            tracing::warn!(target: "playback_control", error = %detail, action = "volume_set", "host_volume_absolute failed");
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
            unreachable!("volume_set cannot produce {err:?}")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use radiobox_voice::skill::IntentVia;
    use serde_json::json;
    use tempfile::TempDir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::Config;
    use crate::server::ServerState;
    use crate::skills::OrchestratorContext;
    use crate::spotify::{Provider, SpotifyClient};

    use super::super::dispatch_playback;
    use super::super::tests_common::{
        bbc_ctx_with_resolver, config_with_resolver, volume_set_resolved, volume_up_resolved,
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
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            shelly_credentials: None,
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
            ..config_with_resolver(resolver.uri())
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base)
            .unwrap_or_else(|_| panic!("no other Arc references at this point"));
        inner.spotify_client = spotify_client;
        inner.playback.seed_provider_for_test(Provider::Spotify);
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

    // ── add-absolute-volume-set: dispatch_volume_set tests ───────────────────

    /// BBC provider: level=7 → POST `{ "absolute_percent": 70 }`, resolver
    /// returns 70%. Envelope has action/provider/level/volume_percent/clamped
    /// and no confirmation (silent on success).
    #[tokio::test]
    async fn bbc_volume_set_happy_posts_absolute_percent() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 70,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = volume_set_resolved(7);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("BBC volume set should succeed");

        assert_eq!(outcome.result["action"], "volume_set");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.result["level"], 7u64);
        assert_eq!(outcome.result["volume_percent"], 70u64);
        assert_eq!(outcome.result["clamped"], false);
        assert!(
            outcome.confirmation.is_none(),
            "volume_set success must be silent"
        );
    }

    /// End-to-end: voice utterance "set volume 7" lands at the resolver with
    /// `{ "absolute_percent": 70 }`. Concatenates the regex matcher (group 3)
    /// and the dispatch (group 4) — the only test that exercises both layers
    /// behind the same `Utterance` entry point a real wake-word turn uses.
    #[tokio::test]
    async fn voice_utterance_set_volume_7_e2e_posts_absolute_percent_70() {
        use radiobox_voice::skill::{Skill, Utterance};

        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(wiremock::matchers::body_json(
                json!({ "absolute_percent": 70 }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 70,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let skill = super::super::PlaybackControlSkill::new();
        let outcome = skill
            .try_dispatch(&ctx, &Utterance::text("set volume 7"))
            .await
            .expect("regex must claim")
            .expect("dispatch must succeed");

        assert_eq!(outcome.result["action"], "volume_set");
        assert_eq!(outcome.result["level"], 7u64);
        assert_eq!(outcome.result["volume_percent"], 70u64);
        assert!(outcome.confirmation.is_none(), "silent on success");
    }

    /// End-to-end: ASR heard "volume seven" as "play volume 7". The stray
    /// leading "play" is stripped and the rest is claimed by the same regex
    /// fast path (no LLM call): the resolver receives `{ "absolute_percent": 70 }`.
    // spec: playback/voice-utterance-play-volume-7-with-a-stray-leading-play-sets-volume-7
    #[tokio::test]
    async fn voice_utterance_play_volume_7_e2e_posts_absolute_percent_70() {
        use radiobox_voice::skill::{Skill, Utterance};

        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(wiremock::matchers::body_json(
                json!({ "absolute_percent": 70 }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 70,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let skill = super::super::PlaybackControlSkill::new();
        let outcome = skill
            .try_dispatch(&ctx, &Utterance::text("play volume 7"))
            .await
            .expect("regex must claim 'play volume 7'")
            .expect("dispatch must succeed");

        assert_eq!(outcome.via, IntentVia::Regex, "no LLM call");
        assert_eq!(outcome.result["action"], "volume_set");
        assert_eq!(outcome.result["level"], 7u64);
        assert_eq!(outcome.result["volume_percent"], 70u64);
        assert!(outcome.confirmation.is_none(), "silent on success");
    }

    /// Spec scenario "Set volume 0 lands at host master 0%": level=0 POSTs
    /// `{ "absolute_percent": 0 }` to the resolver and reports `volume_percent: 0`.
    /// (The "subsequent volume_up from 0 lands at 10%" clause of the scenario is
    /// covered by the existing `bbc_volume_up_posts_to_volume_host` test — the
    /// delta path works unchanged from any starting state.)
    #[tokio::test]
    async fn bbc_volume_set_level_zero_posts_absolute_percent_zero() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(wiremock::matchers::body_json(
                json!({ "absolute_percent": 0 }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 0,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = volume_set_resolved(0);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("BBC volume set 0 should succeed");

        assert_eq!(outcome.result["level"], 0u64);
        assert_eq!(outcome.result["volume_percent"], 0u64);
    }

    /// Spotify provider: level=7 → POST to `/volume/host` (NOT Spotify Web API).
    /// `current_provider=Spotify` labels the envelope `provider: "spotify"`.
    #[tokio::test]
    async fn spotify_volume_set_posts_to_volume_host_not_spotify_api() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        let resolver = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 70,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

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
        let cfg = crate::config::Config {
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-volume-set-test-no-token.json",
            ),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            shelly_credentials: None,
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
            ..config_with_resolver(resolver.uri())
        };
        let base = crate::server::ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base)
            .unwrap_or_else(|_| panic!("no other Arc references at this point"));
        inner.spotify_client = spotify_client;
        inner
            .playback
            .seed_provider_for_test(crate::spotify::Provider::Spotify);
        let ctx = OrchestratorContext::new(Arc::new(inner));

        let cmd = volume_set_resolved(7);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("Spotify volume set via /volume/host should succeed");

        assert_eq!(outcome.result["action"], "volume_set");
        assert_eq!(outcome.result["provider"], "spotify");
        assert_eq!(outcome.result["level"], 7u64);
        assert_eq!(outcome.result["volume_percent"], 70u64);
        assert_eq!(outcome.result["clamped"], false);
        assert!(
            outcome.confirmation.is_none(),
            "volume_set success must be silent"
        );
    }

    /// level=10 → POST `{ "absolute_percent": 100 }`, clamped=true propagates.
    #[tokio::test]
    async fn bbc_volume_set_clamped_surfaces_clamped_true() {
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
        let cmd = volume_set_resolved(10);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("BBC volume set clamped should succeed");

        assert_eq!(outcome.result["action"], "volume_set");
        assert_eq!(outcome.result["level"], 10u64);
        assert_eq!(outcome.result["volume_percent"], 100u64);
        assert_eq!(outcome.result["clamped"], true);
    }

    /// Resolver 5xx → SkillFailure with `resolver_volume_failed` in message.
    #[tokio::test]
    async fn bbc_volume_set_resolver_5xx_returns_failure() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = volume_set_resolved(5);
        let failure = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect_err("resolver 5xx must produce a failure");

        assert!(
            failure.message.contains("resolver_volume_failed"),
            "failure message must contain resolver_volume_failed, got: {}",
            failure.message
        );
    }

    /// Out-of-range level=12 → graceful refusal; NO resolver call; spoken
    /// phrase contains "zero to ten".
    #[tokio::test]
    async fn volume_set_out_of_range_returns_graceful_refusal_without_resolver_call() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 100,
                "clamped": false,
            })))
            .expect(0)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = volume_set_resolved(12);
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("out-of-range must return Ok (graceful refusal)");

        assert_eq!(outcome.result["action"], "volume_set");
        assert_eq!(outcome.result["status"], "level_out_of_range");
        let conf = outcome
            .confirmation
            .expect("out-of-range refusal must have confirmation TTS");
        assert!(
            conf.text.contains("zero to ten"),
            "confirmation must mention 'zero to ten': {}",
            conf.text
        );
    }
}
