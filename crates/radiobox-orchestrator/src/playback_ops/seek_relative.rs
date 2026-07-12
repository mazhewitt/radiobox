//! Provider-aware time-based seek dispatch.
//!
//! Implements the shared routing logic for the SeekRelative action. Voice
//! and MCP adapters call `seek_relative(state, delta_s)` and wrap the
//! structured `SeekRelativeOutcome` / `PlaybackOpsError` into their own
//! envelope.
//!
//! Implementation lands across task groups 5 and 6.

use std::sync::Arc;

use crate::server::ServerState;
use crate::spotify::{NowPlaying, Provider, SpotifyError};

use super::PlaybackOpsError;

/// Reject deltas larger than 12 hours (clearly out-of-bounds for a single
/// utterance). Limit lives here so both adapters get the same gate.
pub(crate) const MAX_DELTA_S: i32 = 43_200;

/// Outcome of a `seek_relative` dispatch.
///
/// `provider` is `"bbc"` / `"spotify"`; `kind` is `"on_demand"` / `"live"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeekRelativeOutcome {
    /// Seek completed cleanly within the seekable range.
    Seeked {
        provider: &'static str,
        kind: &'static str,
        delta_s: i32,
        position_s: Option<i64>,
    },
    /// Forward seek hit the end of the on-demand item (or Spotify track).
    ClampedEnd {
        provider: &'static str,
        kind: &'static str,
        delta_s: i32,
        position_s: Option<i64>,
    },
    /// Rewind seek hit the start of the on-demand item (or Spotify track).
    ClampedBegin {
        provider: &'static str,
        kind: &'static str,
        delta_s: i32,
        position_s: Option<i64>,
    },
    /// Forward delta on live radio, already at the live edge.
    AtLiveEdge { delta_s: i32 },
    /// Forward delta on live radio crossed the edge → shim→master swap.
    SwappedToLive { delta_s: i32 },
    /// Rewind delta on live radio exceeded the seekable buffer.
    RewindOutOfBuffer { delta_s: i32 },
    /// Idle or stopped — nothing is playing to seek through.
    NothingPlaying,
    /// Resolver `/state` fetch failed.
    ResolverUnavailable,
    /// `delta_s == 0` or `|delta_s| > MAX_DELTA_S`. Voice adapter renders
    /// "rewind how much?" / "forward how much?".
    MissingAmount,
}

/// Best-effort title lookup for the `clamped_end` spoken phrase
/// ("at the end of <title>"). Voice adapter calls this AFTER the seek
/// returns `ClampedEnd`, so it doesn't sit on the hot path.
///
/// Lives in `playback_ops` (not the voice adapter) so the anti-drift gate
/// `adapters_do_not_call_forbidden_provider_apis_directly` keeps holding —
/// title reads still belong inside the single-owner zone for routing.
pub async fn best_effort_title(state: &Arc<ServerState>) -> Option<String> {
    let provider = *state.current_provider.read().await;
    match provider {
        Provider::Spotify => match state.spotify_client.currently_playing().await.ok()? {
            crate::spotify::NowPlaying::Playing { title, .. } => Some(title),
            _ => None,
        },
        Provider::Bbc => {
            let st = crate::resolve::playback_state(&state.config).await.ok()?;
            st.get("title").and_then(|v| v.as_str()).map(String::from)
        }
    }
}

/// Provider-aware time-based seek dispatch.
pub async fn seek_relative(
    state: &Arc<ServerState>,
    delta_s: i32,
) -> Result<SeekRelativeOutcome, PlaybackOpsError> {
    // §5.4: caller-side validation. Reject zero and absurd values before any
    // HTTP call so the orchestrator can speak "rewind how much?".
    if delta_s == 0 || delta_s.abs() > MAX_DELTA_S {
        return Ok(SeekRelativeOutcome::MissingAmount);
    }

    // ── Spotify branch ────────────────────────────────────────────────────────
    if *state.current_provider.read().await == Provider::Spotify {
        return seek_spotify(state, delta_s).await;
    }

    // ── BBC branch ────────────────────────────────────────────────────────────
    let resolver_state = match crate::resolve::playback_state(&state.config).await {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(
                target: "playback_control",
                error = %err,
                "resolver state fetch failed during seek_relative"
            );
            return Ok(SeekRelativeOutcome::ResolverUnavailable);
        }
    };

    let state_str = resolver_state
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("idle");
    if matches!(state_str, "idle" | "stopped") {
        return Ok(SeekRelativeOutcome::NothingPlaying);
    }

    let station_id = resolver_state
        .get("stationId")
        .and_then(|v| v.as_str())
        .map(String::from);

    if station_id.is_none() {
        // BBC on-demand → relative_on_demand seek with clamp at both ends.
        return seek_bbc_on_demand(state, delta_s).await;
    }

    // BBC live: sign decides the route.
    if delta_s < 0 {
        // Rewind: use the existing relative_back_from_live mode (positive
        // position_s = rewind by N seconds).
        return seek_bbc_live_rewind(state, delta_s).await;
    }
    // Forward on live: relative_within_buffer handles the shim/master split
    // internally and may return at_live_edge / swapped_to_live.
    seek_bbc_live_forward(state, delta_s).await
}

async fn seek_spotify(
    state: &Arc<ServerState>,
    delta_s: i32,
) -> Result<SeekRelativeOutcome, PlaybackOpsError> {
    // Read current position + track duration.
    if let Some(reason) = state.spotify_client.is_degraded().await {
        return Err(PlaybackOpsError::SpotifyUnauthorised(reason));
    }
    let now_playing = match state.spotify_client.currently_playing().await {
        Ok(np) => np,
        Err(SpotifyError::NoActiveSession) => return Err(PlaybackOpsError::SpotifyNoActiveSession),
        Err(SpotifyError::DeviceNotFound { name }) => {
            return Err(PlaybackOpsError::SpotifyDeviceNotFound(name));
        }
        Err(other) => {
            return Err(PlaybackOpsError::SpotifyRestartFailed(format!("{other}")));
        }
    };

    let (progress_ms, duration_ms) = match now_playing {
        NowPlaying::Playing {
            position_ms,
            duration_ms,
            ..
        } => {
            // duration_ms is Option<u64>; if Spotify omitted it we can't
            // safely clamp, treat as nothing playing.
            let dur = match duration_ms {
                Some(d) => d as i64,
                None => return Ok(SeekRelativeOutcome::NothingPlaying),
            };
            (position_ms as i64, dur)
        }
        NowPlaying::Idle => return Ok(SeekRelativeOutcome::NothingPlaying),
    };

    // Compute the new position with clamping at both ends.
    let delta_ms = (delta_s as i64) * 1000;
    let raw = progress_ms + delta_ms;
    let upper = (duration_ms - 2000).max(0);
    let mut clamped: Option<&'static str> = None;
    if raw <= 0 {
        clamped = Some("begin");
    } else if raw >= duration_ms {
        clamped = Some("end");
    }
    let new_ms = raw.clamp(0, upper);

    // Issue the absolute seek.
    match state
        .spotify_client
        .seek_to_position_ms(new_ms as u32)
        .await
    {
        Ok(()) => {}
        Err(SpotifyError::NoActiveSession) => return Err(PlaybackOpsError::SpotifyNoActiveSession),
        Err(SpotifyError::DeviceNotFound { name }) => {
            return Err(PlaybackOpsError::SpotifyDeviceNotFound(name));
        }
        Err(other) => {
            return Err(PlaybackOpsError::SpotifyRestartFailed(format!("{other}")));
        }
    }

    let position_s = Some(new_ms / 1000);
    Ok(match clamped {
        Some("begin") => SeekRelativeOutcome::ClampedBegin {
            provider: "spotify",
            kind: "track",
            delta_s,
            position_s,
        },
        Some("end") => SeekRelativeOutcome::ClampedEnd {
            provider: "spotify",
            kind: "track",
            delta_s,
            position_s,
        },
        _ => SeekRelativeOutcome::Seeked {
            provider: "spotify",
            kind: "track",
            delta_s,
            position_s,
        },
    })
}

async fn seek_bbc_on_demand(
    state: &Arc<ServerState>,
    delta_s: i32,
) -> Result<SeekRelativeOutcome, PlaybackOpsError> {
    use crate::resolve::{seek_relative as resolve_seek, RelativeSeekKind, RelativeSeekOutcome};

    match resolve_seek(&state.config, delta_s, RelativeSeekKind::OnDemand).await {
        Ok(RelativeSeekOutcome::Ok {
            position_s,
            clamped,
        }) => match clamped {
            None => Ok(SeekRelativeOutcome::Seeked {
                provider: "bbc",
                kind: "on_demand",
                delta_s,
                position_s: position_s.map(|p| p as i64),
            }),
            Some(ref c) if c == "end" => Ok(SeekRelativeOutcome::ClampedEnd {
                provider: "bbc",
                kind: "on_demand",
                delta_s,
                position_s: position_s.map(|p| p as i64),
            }),
            Some(ref c) if c == "begin" => Ok(SeekRelativeOutcome::ClampedBegin {
                provider: "bbc",
                kind: "on_demand",
                delta_s,
                position_s: position_s.map(|p| p as i64),
            }),
            Some(_) => Ok(SeekRelativeOutcome::Seeked {
                provider: "bbc",
                kind: "on_demand",
                delta_s,
                position_s: position_s.map(|p| p as i64),
            }),
        },
        Ok(RelativeSeekOutcome::NothingPlaying) => Ok(SeekRelativeOutcome::NothingPlaying),
        Ok(RelativeSeekOutcome::WrongKind) => Ok(SeekRelativeOutcome::NothingPlaying),
        Ok(RelativeSeekOutcome::AtLiveEdge) => Ok(SeekRelativeOutcome::AtLiveEdge { delta_s }),
        Ok(RelativeSeekOutcome::SwappedToLive) => {
            Ok(SeekRelativeOutcome::SwappedToLive { delta_s })
        }
        Ok(RelativeSeekOutcome::OutOfBuffer) => {
            Ok(SeekRelativeOutcome::RewindOutOfBuffer { delta_s })
        }
        Err(err) => Err(PlaybackOpsError::ResolverSeekFailed(format!("{err}"))),
    }
}

async fn seek_bbc_live_rewind(
    state: &Arc<ServerState>,
    delta_s: i32,
) -> Result<SeekRelativeOutcome, PlaybackOpsError> {
    // delta_s < 0; resolver's relative_back_from_live takes positive seconds.
    use crate::resolve::{seek, SeekMode, SeekOutcome};

    let positive = (-delta_s) as u32;
    match seek(&state.config, positive, SeekMode::RelativeBackFromLive).await {
        Ok(SeekOutcome::Ok { rewound_s: _, .. }) => Ok(SeekRelativeOutcome::Seeked {
            provider: "bbc",
            kind: "live",
            delta_s,
            position_s: None,
        }),
        Ok(SeekOutcome::OutOfBuffer { .. }) => {
            Ok(SeekRelativeOutcome::RewindOutOfBuffer { delta_s })
        }
        Ok(SeekOutcome::NoActivePlayback) | Ok(SeekOutcome::NoActiveLivePlayback) => {
            Ok(SeekRelativeOutcome::NothingPlaying)
        }
        Err(err) => Err(PlaybackOpsError::ResolverSeekFailed(format!("{err}"))),
    }
}

async fn seek_bbc_live_forward(
    state: &Arc<ServerState>,
    delta_s: i32,
) -> Result<SeekRelativeOutcome, PlaybackOpsError> {
    use crate::resolve::{seek_relative as resolve_seek, RelativeSeekKind, RelativeSeekOutcome};

    match resolve_seek(&state.config, delta_s, RelativeSeekKind::WithinBuffer).await {
        Ok(RelativeSeekOutcome::Ok {
            position_s,
            clamped: _,
        }) => Ok(SeekRelativeOutcome::Seeked {
            provider: "bbc",
            kind: "live",
            delta_s,
            position_s: position_s.map(|p| p as i64),
        }),
        Ok(RelativeSeekOutcome::AtLiveEdge) => Ok(SeekRelativeOutcome::AtLiveEdge { delta_s }),
        Ok(RelativeSeekOutcome::SwappedToLive) => {
            Ok(SeekRelativeOutcome::SwappedToLive { delta_s })
        }
        Ok(RelativeSeekOutcome::OutOfBuffer) => {
            Ok(SeekRelativeOutcome::RewindOutOfBuffer { delta_s })
        }
        Ok(RelativeSeekOutcome::NothingPlaying) => Ok(SeekRelativeOutcome::NothingPlaying),
        Ok(RelativeSeekOutcome::WrongKind) => Ok(SeekRelativeOutcome::NothingPlaying),
        Err(err) => Err(PlaybackOpsError::ResolverSeekFailed(format!("{err}"))),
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

    use super::{seek_relative, SeekRelativeOutcome};

    /// Base config with `dry_run: false` and a placeholder `resolver_url`
    /// that tests override by building a dedicated BBC state.
    fn test_config() -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir().join(format!(
                "radiobox-seek-relative-test-{}.json",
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
                "radiobox-seek-relative-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-seek-relative-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-seek-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-seek-relative-test-no-token.json",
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

    /// Build a BBC ServerState that routes resolver calls to `resolver`.
    fn bbc_state(resolver: &MockServer) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url: resolver.uri(),
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
    }

    /// Build a Spotify ServerState pointing at wiremock `accounts` and `api`
    /// servers. Mirrors the pattern in `skip.rs::tests`.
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
                "scopes": "user-modify-playback-state user-read-currently-playing",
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
                "/tmp/radiobox-seek-relative-test-no-token.json",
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

    // ── Validation gate ──────────────────────────────────────────────────────

    /// delta_s == 0 must return MissingAmount before any HTTP call (Spotify
    /// provider, no mocks mounted — any HTTP attempt would fail the test).
    #[tokio::test]
    async fn delta_zero_returns_missing_amount() {
        let resolver = MockServer::start().await;
        // Use BBC provider state so no Spotify HTTP calls are attempted either.
        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, 0)
            .await
            .expect("delta_zero should not error");
        assert_eq!(outcome, SeekRelativeOutcome::MissingAmount);
    }

    /// |delta_s| > MAX_DELTA_S must also return MissingAmount before any call.
    #[tokio::test]
    async fn delta_too_large_returns_missing_amount() {
        let resolver = MockServer::start().await;
        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, 43_201)
            .await
            .expect("delta_too_large should not error");
        assert_eq!(outcome, SeekRelativeOutcome::MissingAmount);
    }

    // ── BBC resolver unavailable ─────────────────────────────────────────────

    /// When the resolver is unreachable (nothing mounted on the server, or
    /// pointed at an unbound port), seek_relative returns ResolverUnavailable.
    #[tokio::test]
    async fn bbc_resolver_unavailable() {
        // Port 1 is almost always refused; use it to simulate an unreachable resolver.
        let cfg = Config {
            resolver_url: "http://127.0.0.1:1".to_string(),
            ..test_config()
        };
        let state = Arc::new(ServerState::new(cfg).expect("state"));
        let outcome = seek_relative(&state, 60)
            .await
            .expect("resolver unavailable should not error");
        assert_eq!(outcome, SeekRelativeOutcome::ResolverUnavailable);
    }

    // ── BBC idle ─────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn bbc_idle_returns_nothing_playing() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "idle"
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, 60)
            .await
            .expect("idle should not error");
        assert_eq!(outcome, SeekRelativeOutcome::NothingPlaying);
    }

    // ── BBC on-demand ────────────────────────────────────────────────────────

    /// Mid-episode forward seek: resolver returns ok:true with no clamping.
    #[tokio::test]
    async fn bbc_on_demand_mid_episode_forward() {
        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "PM"
            })))
            .mount(&resolver)
            .await;

        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": {
                    "position_s": 900,
                    "clamped": null
                }
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, 300)
            .await
            .expect("on_demand forward should not error");

        assert_eq!(
            outcome,
            SeekRelativeOutcome::Seeked {
                provider: "bbc",
                kind: "on_demand",
                delta_s: 300,
                position_s: Some(900),
            }
        );
    }

    /// Forward seek hits the end: resolver returns clamped: "end".
    #[tokio::test]
    async fn bbc_on_demand_clamped_end() {
        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "PM"
            })))
            .mount(&resolver)
            .await;

        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": {
                    "position_s": 1798,
                    "clamped": "end"
                }
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, 300)
            .await
            .expect("on_demand clamped_end should not error");

        assert_eq!(
            outcome,
            SeekRelativeOutcome::ClampedEnd {
                provider: "bbc",
                kind: "on_demand",
                delta_s: 300,
                position_s: Some(1798),
            }
        );
    }

    // ── BBC live rewind ──────────────────────────────────────────────────────

    /// Live rewind within buffer: resolver returns ok:true with rewound_s.
    #[tokio::test]
    async fn bbc_live_rewind_routes_to_relative_back_from_live() {
        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_four",
                "title": "PM"
            })))
            .mount(&resolver)
            .await;

        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "rewound_s": 300
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, -300)
            .await
            .expect("live rewind should not error");

        assert_eq!(
            outcome,
            SeekRelativeOutcome::Seeked {
                provider: "bbc",
                kind: "live",
                delta_s: -300,
                position_s: None,
            }
        );
    }

    /// Live rewind exceeds the HLS buffer: resolver returns ok:false with
    /// seek_out_of_buffer.
    #[tokio::test]
    async fn bbc_live_rewind_out_of_buffer() {
        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_four"
            })))
            .mount(&resolver)
            .await;

        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": {
                    "kind": "seek_out_of_buffer",
                    "buffered_s": 2000
                }
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, -9999)
            .await
            .expect("out of buffer should not error");

        assert_eq!(
            outcome,
            SeekRelativeOutcome::RewindOutOfBuffer { delta_s: -9999 }
        );
    }

    // ── BBC live forward ─────────────────────────────────────────────────────

    /// Forward on live radio while already at the live edge.
    #[tokio::test]
    async fn bbc_live_forward_at_edge() {
        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_four"
            })))
            .mount(&resolver)
            .await;

        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": {
                    "status": "at_live_edge"
                }
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, 60)
            .await
            .expect("at_live_edge should not error");

        assert_eq!(outcome, SeekRelativeOutcome::AtLiveEdge { delta_s: 60 });
    }

    /// Forward on live radio crosses the live edge → shim→master swap.
    #[tokio::test]
    async fn bbc_live_forward_swap_to_master() {
        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_four"
            })))
            .mount(&resolver)
            .await;

        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": {
                    "status": "swapped_to_live"
                }
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state(&resolver);
        let outcome = seek_relative(&state, 60)
            .await
            .expect("swapped_to_live should not error");

        assert_eq!(outcome, SeekRelativeOutcome::SwappedToLive { delta_s: 60 });
    }

    // ── Spotify ──────────────────────────────────────────────────────────────

    /// Mid-track forward seek: currently-playing returns progress + duration,
    /// PUT seek returns 204.
    #[tokio::test]
    async fn spotify_mid_track_forward() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "progress_ms": 30000,
                "item": {
                    "name": "Track",
                    "duration_ms": 180000,
                    "artists": [{"name": "Artist"}]
                }
            })))
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .and(query_param("position_ms", "60000"))
            .and(query_param("device_id", "dev-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let outcome = seek_relative(&state, 30)
            .await
            .expect("spotify mid-track forward should not error");

        assert_eq!(
            outcome,
            SeekRelativeOutcome::Seeked {
                provider: "spotify",
                kind: "track",
                delta_s: 30,
                position_s: Some(60),
            }
        );
    }

    /// Forward past duration: clamped to duration_ms - 2000.
    #[tokio::test]
    async fn spotify_clamped_end_when_past_duration() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // progress 170s, duration 180s, delta +60s → raw 230000 > 180000 → clamp to 178000
        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "progress_ms": 170000,
                "item": {
                    "name": "Track",
                    "duration_ms": 180000,
                    "artists": [{"name": "Artist"}]
                }
            })))
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .and(query_param("position_ms", "178000"))
            .and(query_param("device_id", "dev-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let outcome = seek_relative(&state, 60)
            .await
            .expect("spotify clamp_end should not error");

        assert_eq!(
            outcome,
            SeekRelativeOutcome::ClampedEnd {
                provider: "spotify",
                kind: "track",
                delta_s: 60,
                position_s: Some(178),
            }
        );
    }

    /// Rewind past zero: clamped to 0.
    #[tokio::test]
    async fn spotify_clamped_begin_when_before_zero() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // progress 10s, delta -60s → raw -50000 < 0 → clamp to 0
        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "progress_ms": 10000,
                "item": {
                    "name": "Track",
                    "duration_ms": 180000,
                    "artists": [{"name": "Artist"}]
                }
            })))
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .and(query_param("position_ms", "0"))
            .and(query_param("device_id", "dev-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let outcome = seek_relative(&state, -60)
            .await
            .expect("spotify clamp_begin should not error");

        assert_eq!(
            outcome,
            SeekRelativeOutcome::ClampedBegin {
                provider: "spotify",
                kind: "track",
                delta_s: -60,
                position_s: Some(0),
            }
        );
    }

    /// currently-playing returns 204 (idle): seek returns NothingPlaying.
    #[tokio::test]
    async fn spotify_device_disappeared() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let outcome = seek_relative(&state, 30)
            .await
            .expect("spotify idle should not error");

        assert_eq!(outcome, SeekRelativeOutcome::NothingPlaying);
    }
}
