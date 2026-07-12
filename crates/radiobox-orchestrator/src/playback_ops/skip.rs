//! Provider-aware skip dispatch.
//!
//! Implements the shared routing logic for Next and Previous actions.
//! Voice and MCP adapters call `skip(state, direction)` and wrap the
//! structured `SkipOutcome` / `PlaybackOpsError` into their own envelope.

use std::sync::Arc;

use crate::server::ServerState;
use crate::spotify::{Provider, SpotifyError};

use super::PlaybackOpsError;

/// Which direction the skip should go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipDirection {
    Next,
    Previous,
}

/// Outcome of a successful skip dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipOutcome {
    /// Spotify received the skip command and accepted it.
    SpotifyOk,
    /// BBC live radio has no skip concept — graceful refusal, no side effect.
    BbcNotSupported,
}

/// Provider-aware skip dispatch.
///
/// Reads `current_provider` from `state` and routes to the appropriate
/// backend. BBC returns a graceful `BbcNotSupported` (no side effect).
/// Spotify calls `next()` or `previous()` on the Spotify client.
pub async fn skip(
    state: &Arc<ServerState>,
    direction: SkipDirection,
) -> Result<SkipOutcome, PlaybackOpsError> {
    let provider = *state.current_provider.read().await;
    match provider {
        Provider::Bbc => Ok(SkipOutcome::BbcNotSupported),
        Provider::Spotify => {
            if let Some(reason) = state.spotify_client.is_degraded().await {
                return Err(PlaybackOpsError::SpotifyUnauthorised(reason));
            }
            let result = match direction {
                SkipDirection::Next => state.spotify_client.next().await,
                SkipDirection::Previous => state.spotify_client.previous().await,
            };
            match result {
                Ok(()) => Ok(SkipOutcome::SpotifyOk),
                Err(SpotifyError::NoActiveSession) => Err(PlaybackOpsError::SpotifyNoActiveSession),
                Err(err @ SpotifyError::DeviceNotFound { .. }) => {
                    Err(PlaybackOpsError::SpotifyDeviceNotFound(format!("{err}")))
                }
                Err(other) => Err(PlaybackOpsError::SpotifySkipFailed(format!("{other}"))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path, path_regex, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;
    use crate::spotify::{Provider, SpotifyClient};

    use super::{skip, PlaybackOpsError, SkipDirection, SkipOutcome};

    fn test_config() -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: true,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir().join(format!(
                "radiobox-playback-ops-test-{}.json",
                uuid::Uuid::new_v4()
            )),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir().join(format!(
                "radiobox-playback-ops-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-playback-ops-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-playback-ops-test-no-token.json",
            ),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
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
        }
    }

    fn bbc_state() -> Arc<ServerState> {
        // current_provider defaults to Bbc — no mutation needed.
        ServerState::new(test_config()).expect("state")
    }

    async fn spotify_state(
        dir: &TempDir,
        accounts: &MockServer,
        api: &MockServer,
    ) -> Arc<ServerState> {
        let token_path = dir.path().join("spotify-token.json");
        std::fs::write(
            &token_path,
            serde_json::to_string(&json!({
                "refresh_token": "RT",
                "client_id": "test_client_id",
                "obtained_at": 0u64,
                "scopes": "user-modify-playback-state",
            }))
            .unwrap(),
        )
        .unwrap();

        // Token refresh mock.
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT",
                "refresh_token": "RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(accounts)
            .await;

        // Device lookup mock.
        Mock::given(method("GET"))
            .and(path_regex("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}]
            })))
            .mount(api)
            .await;

        let spotify_client = Arc::new(
            SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
        );

        let cfg = Config {
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-playback-ops-test-no-token.json",
            ),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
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
            ..test_config()
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.spotify_client = spotify_client;
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        Arc::new(inner)
    }

    // ── Test 1: BBC provider → BbcNotSupported, no Spotify call ─────────────

    #[tokio::test]
    async fn bbc_next_returns_not_supported_no_spotify_call() {
        let state = bbc_state();
        let outcome = skip(&state, SkipDirection::Next)
            .await
            .expect("BBC skip should not error");
        assert_eq!(outcome, SkipOutcome::BbcNotSupported);
    }

    #[tokio::test]
    async fn bbc_previous_returns_not_supported_no_spotify_call() {
        let state = bbc_state();
        let outcome = skip(&state, SkipDirection::Previous)
            .await
            .expect("BBC previous skip should not error");
        assert_eq!(outcome, SkipOutcome::BbcNotSupported);
    }

    // ── Test 2: Spotify degraded → SpotifyUnauthorised ──────────────────────

    #[tokio::test]
    async fn spotify_degraded_returns_unauthorised_error() {
        // Build a state with Spotify provider but a missing token file so the
        // client is degraded at construction.
        let cfg = Config {
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-playback-ops-test-no-token-degraded.json",
            ),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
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
            ..test_config()
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        // Switch provider to Spotify; client is already degraded (missing token).
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        let state = Arc::new(inner);

        let err = skip(&state, SkipDirection::Next)
            .await
            .expect_err("degraded Spotify should produce an error");

        assert!(
            matches!(err, PlaybackOpsError::SpotifyUnauthorised(_)),
            "expected SpotifyUnauthorised, got {err:?}"
        );
    }

    // ── Test 3: Spotify happy path → SpotifyOk, correct endpoint hit ────────

    #[tokio::test]
    async fn spotify_next_calls_player_next_endpoint() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .and(query_param("device_id", "dev-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let outcome = skip(&state, SkipDirection::Next)
            .await
            .expect("Spotify next should succeed");

        assert_eq!(outcome, SkipOutcome::SpotifyOk);
        // Wiremock `.expect(1)` is verified on drop of `api`.
    }

    #[tokio::test]
    async fn spotify_previous_calls_player_previous_endpoint() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/previous"))
            .and(query_param("device_id", "dev-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let outcome = skip(&state, SkipDirection::Previous)
            .await
            .expect("Spotify previous should succeed");

        assert_eq!(outcome, SkipOutcome::SpotifyOk);
    }

    // ── Test 4: Spotify NoActiveSession → SpotifyNoActiveSession ────────────

    #[tokio::test]
    async fn spotify_no_active_session_maps_to_correct_error() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // 404 on next → SpotifyError::NoActiveSession in the client.
        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let err = skip(&state, SkipDirection::Next)
            .await
            .expect_err("NoActiveSession should produce an error");

        assert!(
            matches!(err, PlaybackOpsError::SpotifyNoActiveSession),
            "expected SpotifyNoActiveSession, got {err:?}"
        );
    }

    // ── Test 5: Generic Spotify error → SpotifySkipFailed ───────────────────

    #[tokio::test]
    async fn spotify_generic_error_maps_to_skip_failed() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // 500 on next → generic unreachable/rejected error.
        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let err = skip(&state, SkipDirection::Next)
            .await
            .expect_err("server error should produce an error");

        assert!(
            matches!(err, PlaybackOpsError::SpotifySkipFailed(_)),
            "expected SpotifySkipFailed, got {err:?}"
        );
    }
}
