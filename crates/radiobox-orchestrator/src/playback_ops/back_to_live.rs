//! Provider-aware back-to-live dispatch — precheck + seek split.
//!
//! `back_to_live_precheck` classifies eligibility (no side effects beyond
//! the resolver `/state` read). `back_to_live_seek` does the actual
//! `seek(LiveEdge)`. Voice adapter joins the seek with TTS; MCP adapter
//! calls them sequentially with no TTS.

use std::sync::Arc;

use crate::server::ServerState;
use crate::spotify::Provider;

use super::PlaybackOpsError;

/// Result of the eligibility precheck for back-to-live.
///
/// Returned by `back_to_live_precheck`; the adapter short-circuits on any
/// variant other than `LiveReady`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackToLivePrecheck {
    /// BBC live radio is currently playing — seek is appropriate.
    LiveReady,
    /// Current provider is Spotify — no live concept.
    NotApplicableSpotify,
    /// Resolver `/state` fetch failed.
    ResolverUnavailable,
    /// Resolver reports idle / stopped.
    NothingPlaying,
    /// BBC on-demand episode (no `stationId`) — no live edge to seek to.
    OnDemandNoOp,
}

/// Outcome of a successful back-to-live seek.
///
/// Returned by `back_to_live_seek` on `Ok(_)`. Failures map to
/// `PlaybackOpsError::ResolverSeekFailed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackToLiveSeekOutcome {
    /// Seek succeeded. `swapped` indicates whether the resolver actually
    /// swapped from the manifest-shim URL to the master live URL (i.e.
    /// whether mpv was killed and respawned).
    Ok { swapped: bool },
    /// Race: resolver reported playing on `/state` but live_edge says no
    /// active live session (or the playing item changed mid-call).
    NothingPlaying,
    /// Defensive arm — live_edge mode doesn't pre-check seekable ranges,
    /// so this should not fire in practice; preserved in case the resolver
    /// contract drifts.
    OutOfBuffer,
}

/// Classify whether a back-to-live seek is appropriate for the current state.
///
/// Reads `current_provider` and (if BBC) fetches resolver `/state`. Returns
/// `LiveReady` only when BBC live radio is confirmed playing with a `stationId`.
/// No seek is performed.
pub async fn back_to_live_precheck(state: &Arc<ServerState>) -> BackToLivePrecheck {
    // 1. Spotify → not applicable
    if *state.current_provider.read().await == Provider::Spotify {
        return BackToLivePrecheck::NotApplicableSpotify;
    }

    // 2. Fetch resolver state
    let resolver_state = match crate::resolve::playback_state(&state.config).await {
        Ok(v) => v,
        Err(_) => return BackToLivePrecheck::ResolverUnavailable,
    };

    // 3. idle / stopped → nothing playing
    let state_str = resolver_state
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("idle");
    if matches!(state_str, "idle" | "stopped") {
        return BackToLivePrecheck::NothingPlaying;
    }

    // 4. No stationId → on-demand, no live edge
    if resolver_state
        .get("stationId")
        .and_then(|v| v.as_str())
        .is_none()
    {
        return BackToLivePrecheck::OnDemandNoOp;
    }

    // 5. BBC live radio confirmed
    BackToLivePrecheck::LiveReady
}

/// Perform the back-to-live seek. Does NOT invoke TTS — that is the adapter's
/// responsibility.
///
/// Calls `seek(LiveEdge)` and maps `SeekOutcome` to `BackToLiveSeekOutcome`.
/// Resolver errors map to `PlaybackOpsError::ResolverSeekFailed`.
pub async fn back_to_live_seek(
    state: &Arc<ServerState>,
) -> Result<BackToLiveSeekOutcome, PlaybackOpsError> {
    use crate::resolve::{seek, SeekMode, SeekOutcome};
    match seek(&state.config, 0, SeekMode::LiveEdge).await {
        Ok(SeekOutcome::Ok { swapped, .. }) => Ok(BackToLiveSeekOutcome::Ok {
            swapped: swapped.unwrap_or(false),
        }),
        Ok(SeekOutcome::NoActiveLivePlayback) | Ok(SeekOutcome::NoActivePlayback) => {
            Ok(BackToLiveSeekOutcome::NothingPlaying)
        }
        Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(BackToLiveSeekOutcome::OutOfBuffer),
        Err(err) => Err(PlaybackOpsError::ResolverSeekFailed(format!("{err}"))),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;
    use crate::spotify::Provider;

    use super::{
        back_to_live_precheck, back_to_live_seek, BackToLivePrecheck, BackToLiveSeekOutcome,
        PlaybackOpsError,
    };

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
                "radiobox-back-to-live-test-{}.json",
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
                "radiobox-back-to-live-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-back-to-live-test-prefs-{}.json",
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
                "/tmp/radiobox-back-to-live-test-no-token.json",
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

    /// Default state: BBC provider, closed-port resolver (so any resolver call
    /// will fail with connection refused — tests that need resolver access must
    /// use `state_with_resolver`).
    fn bbc_state() -> Arc<ServerState> {
        ServerState::new(test_config()).expect("state")
    }

    /// State wired to a wiremock resolver URI (BBC provider by default).
    fn state_with_resolver(resolver_url: String) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
    }

    /// Switch an existing `ServerState` to Spotify provider.
    async fn with_spotify_provider(state: Arc<ServerState>) -> Arc<ServerState> {
        let mut inner =
            Arc::try_unwrap(state).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        Arc::new(inner)
    }

    // ── Precheck tests ────────────────────────────────────────────────────────

    /// Precheck test 1: Spotify provider → NotApplicableSpotify, no resolver call.
    #[tokio::test]
    async fn precheck_spotify_returns_not_applicable_no_resolver_call() {
        // No wiremock started — if resolver were called it would fail with
        // connection refused to port 9, not hang. The test asserts the
        // variant without mounting any mock, so any resolver call would
        // cause a ResolverUnavailable response, not NotApplicableSpotify.
        let state = bbc_state();
        let state = with_spotify_provider(state).await;
        let result = back_to_live_precheck(&state).await;
        assert_eq!(result, BackToLivePrecheck::NotApplicableSpotify);
    }

    /// Precheck test 2: BBC + resolver unreachable → ResolverUnavailable.
    #[tokio::test]
    async fn precheck_bbc_resolver_unreachable_returns_resolver_unavailable() {
        // Port 1 is privileged/closed on macOS — connection refused immediately.
        let state = state_with_resolver("http://127.0.0.1:1".to_string());
        let result = back_to_live_precheck(&state).await;
        assert_eq!(result, BackToLivePrecheck::ResolverUnavailable);
    }

    /// Precheck test 3: BBC + resolver returns idle → NothingPlaying.
    #[tokio::test]
    async fn precheck_bbc_idle_returns_nothing_playing() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_precheck(&state).await;
        assert_eq!(result, BackToLivePrecheck::NothingPlaying);
    }

    /// Precheck test 4: BBC + resolver returns stopped → NothingPlaying.
    #[tokio::test]
    async fn precheck_bbc_stopped_returns_nothing_playing() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "stopped" })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_precheck(&state).await;
        assert_eq!(result, BackToLivePrecheck::NothingPlaying);
    }

    /// Precheck test 5: BBC + playing but no stationId → OnDemandNoOp.
    #[tokio::test]
    async fn precheck_bbc_playing_no_station_id_returns_on_demand_no_op() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_precheck(&state).await;
        assert_eq!(result, BackToLivePrecheck::OnDemandNoOp);
    }

    /// Precheck test 6: BBC + playing with stationId → LiveReady.
    #[tokio::test]
    async fn precheck_bbc_playing_with_station_id_returns_live_ready() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_precheck(&state).await;
        assert_eq!(result, BackToLivePrecheck::LiveReady);
    }

    // ── Seek tests ────────────────────────────────────────────────────────────

    /// Seek test 1: resolver returns ok:true + swapped:true → Ok { swapped: true }.
    #[tokio::test]
    async fn seek_swapped_true_returns_ok_swapped_true() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "mode": "live_edge",
                "swapped": true,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_seek(&state)
            .await
            .expect("seek should succeed");
        assert_eq!(result, BackToLiveSeekOutcome::Ok { swapped: true });
    }

    /// Seek test 2: resolver returns ok:true + swapped:false → Ok { swapped: false }.
    #[tokio::test]
    async fn seek_swapped_false_returns_ok_swapped_false() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "mode": "live_edge",
                "swapped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_seek(&state)
            .await
            .expect("seek should succeed");
        assert_eq!(result, BackToLiveSeekOutcome::Ok { swapped: false });
    }

    /// Seek test 3: resolver returns 409 with no_active_live_playback → NothingPlaying.
    #[tokio::test]
    async fn seek_no_active_live_playback_returns_nothing_playing() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(409).set_body_json(json!({
                "error": { "kind": "no_active_live_playback" }
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_seek(&state)
            .await
            .expect("seek should return NothingPlaying not Err");
        assert_eq!(result, BackToLiveSeekOutcome::NothingPlaying);
    }

    /// Seek test 4: resolver returns out-of-buffer (ok:false) → OutOfBuffer.
    #[tokio::test]
    async fn seek_out_of_buffer_returns_out_of_buffer() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": { "buffered_s": 1800 }
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let result = back_to_live_seek(&state)
            .await
            .expect("seek should return OutOfBuffer not Err");
        assert_eq!(result, BackToLiveSeekOutcome::OutOfBuffer);
    }

    /// Seek test 5: resolver returns 5xx → Err(ResolverSeekFailed).
    #[tokio::test]
    async fn seek_resolver_5xx_returns_resolver_seek_failed() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let err = back_to_live_seek(&state)
            .await
            .expect_err("5xx should produce an error");
        assert!(
            matches!(err, PlaybackOpsError::ResolverSeekFailed(_)),
            "expected ResolverSeekFailed, got {err:?}"
        );
    }
}
