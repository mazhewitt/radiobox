//! Thin volume dispatch via the host ALSA mixer.
//!
//! Volume is not provider-routed: §D9 of the playback design forbids the
//! Spotify Web API volume endpoint, so both providers collapse to a single
//! `resolve::host_volume` call. This module lives under `playback_ops` for
//! discoverability — playback controls belong together.

use std::sync::Arc;

use crate::server::ServerState;

use super::PlaybackOpsError;

/// Signed delta percent for a volume adjustment (e.g. +10 / -10).
///
/// A type alias rather than a newtype because the adapters and
/// `resolve::host_volume` already use `i32` and there is no invariant to
/// enforce (any signed integer is valid; the resolver clamps).
pub type VolumeDelta = i32;

/// Outcome of a successful volume dispatch.
///
/// The current ALSA Master percent after the adjustment, plus `clamped` if
/// the resolver clamped to 0/100. The adapter labels the envelope with
/// `current_provider` separately — there is no per-provider variant here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeOutcome {
    pub volume_percent: u8,
    pub clamped: bool,
}

/// Adjust the host ALSA volume by `delta` percent.
///
/// Delegates directly to `resolve::host_volume`. The caller (voice or MCP
/// adapter) decides the ±10 default delta from `VolumeUp` / `VolumeDown`.
pub async fn volume(
    state: &Arc<ServerState>,
    delta: VolumeDelta,
) -> Result<VolumeOutcome, PlaybackOpsError> {
    match crate::resolve::host_volume(&state.config, delta).await {
        Ok(result) => Ok(VolumeOutcome {
            volume_percent: result.volume_percent,
            clamped: result.clamped,
        }),
        Err(err) => Err(PlaybackOpsError::ResolverVolumeFailed(format!("{err}"))),
    }
}

/// Set the host ALSA volume to an absolute `percent` (0–100).
///
/// Delegates to `resolve::host_volume_absolute`. Use for `VolumeSet` actions
/// where the target level is known rather than a signed delta.
pub async fn volume_set(
    state: &Arc<ServerState>,
    percent: u8,
) -> Result<VolumeOutcome, PlaybackOpsError> {
    match crate::resolve::host_volume_absolute(&state.config, percent).await {
        Ok(result) => Ok(VolumeOutcome {
            volume_percent: result.volume_percent,
            clamped: result.clamped,
        }),
        Err(err) => Err(PlaybackOpsError::ResolverVolumeFailed(format!("{err}"))),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;

    use super::{volume, PlaybackOpsError, VolumeOutcome};

    fn test_config() -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false, // must be false so we hit the real HTTP path
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir().join(format!(
                "radiobox-volume-test-{}.json",
                uuid::Uuid::new_v4()
            )),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir()
                .join(format!("radiobox-volume-test-act-{}", uuid::Uuid::new_v4())),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-volume-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-volume-test-no-token.json"),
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

    fn state_with_resolver(resolver_url: String) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
    }

    // ── Test 1: happy path, positive delta ───────────────────────────────────

    #[tokio::test]
    async fn happy_path_positive_delta_posts_to_volume_host() {
        let resolver = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(body_json(json!({ "delta_percent": 10 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 60,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = volume(&state, 10).await.expect("should succeed");

        assert_eq!(
            outcome,
            VolumeOutcome {
                volume_percent: 60,
                clamped: false
            }
        );
        // wiremock .expect(1) verified on drop
    }

    // ── Test 2: negative delta passes through correctly ──────────────────────

    #[tokio::test]
    async fn negative_delta_posts_correct_body() {
        let resolver = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(body_json(json!({ "delta_percent": -10 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 40,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = volume(&state, -10).await.expect("should succeed");

        assert_eq!(
            outcome,
            VolumeOutcome {
                volume_percent: 40,
                clamped: false
            }
        );
    }

    // ── Test 3: clamped response propagates ──────────────────────────────────

    #[tokio::test]
    async fn clamped_response_propagates_clamped_true() {
        let resolver = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 100,
                "clamped": true,
            })))
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = volume(&state, 10).await.expect("should succeed");

        assert_eq!(
            outcome,
            VolumeOutcome {
                volume_percent: 100,
                clamped: true
            }
        );
    }

    // ── Test 4: resolver 5xx → ResolverVolumeFailed ──────────────────────────

    #[tokio::test]
    async fn resolver_5xx_maps_to_resolver_volume_failed() {
        let resolver = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let err = volume(&state, 10)
            .await
            .expect_err("5xx should produce an error");

        assert!(
            matches!(err, PlaybackOpsError::ResolverVolumeFailed(_)),
            "expected ResolverVolumeFailed, got {err:?}"
        );
    }

    // ── Test 5: volume_set happy path ────────────────────────────────────────

    #[tokio::test]
    async fn volume_set_happy_path_posts_absolute_percent() {
        use super::volume_set;

        let resolver = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(body_json(json!({ "absolute_percent": 70 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 70,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = volume_set(&state, 70).await.expect("should succeed");

        assert_eq!(
            outcome,
            VolumeOutcome {
                volume_percent: 70,
                clamped: false
            }
        );
    }

    // ── Test 6: volume_set resolver 5xx → ResolverVolumeFailed ───────────────

    #[tokio::test]
    async fn volume_set_resolver_5xx_maps_to_resolver_volume_failed() {
        use super::volume_set;

        let resolver = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let err = volume_set(&state, 70)
            .await
            .expect_err("5xx should produce an error");

        assert!(
            matches!(err, PlaybackOpsError::ResolverVolumeFailed(_)),
            "expected ResolverVolumeFailed, got {err:?}"
        );
    }
}
