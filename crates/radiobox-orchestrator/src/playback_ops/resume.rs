//! Provider-named resume dispatch ("resume the BBC", "resume Spotify").
//!
//! Single owner of the warm-unpause / cold-replay-with-seek / nothing-playing
//! routing for a [`ResumeTarget`]. Voice (`skills/playback_control/
//! resume_provider.rs`) and MCP (`http/playback.rs`) adapters call
//! [`resume_provider`] and render the [`ResumeProviderOutcome`] into their own
//! envelope / spoken confirmation. See `provider-named-resume` design D2/D4.

use std::sync::Arc;

use radiobox_common::types::ContentType;
use radiobox_voice::ResumeTarget;

use crate::server::{BbcContentKind, ServerState};
use crate::spotify::{Provider, SpotifyError};

use super::PlaybackOpsError;

/// Result of a provider-named resume. Carries exactly what the confirmation
/// layer needs to speak the right phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeProviderOutcome {
    /// BBC live radio resumed by rejoining the live edge (a fresh resolve;
    /// see `resume_bbc`). Confirmation is station-only ("Resuming Radio 4").
    BbcLive { station_id: String },
    /// BBC on-demand programme resumed.
    BbcOnDemand { title: String },
    /// Spotify resumed (warm unpause or cold replay). Music is the ack — no
    /// spoken confirmation; `name` is carried for logging/observability.
    Spotify { name: String },
    /// The named provider has not played this session (`last_P == None`).
    NothingPlaying { target: ResumeTarget },
}

/// Resolve and execute a provider-named resume. On success (warm or cold)
/// flips `current_provider` to the named provider and marks it playing so the
/// wake/listen duck does not implicitly resume the other provider. Does NOT
/// pause the outgoing provider — on the voice path the listen duck already
/// did; the MCP adapter calls [`pause_other_provider`] first.
pub async fn resume_provider(
    state: &Arc<ServerState>,
    target: ResumeTarget,
) -> Result<ResumeProviderOutcome, PlaybackOpsError> {
    // Decide up front whether the named provider has anything to resume. A
    // provider records its per-provider memory on every successful play, so
    // `None` ⇒ it never played this session ⇒ nothing to resume — and we must
    // NOT pause the *other* (currently-playing) provider in that case.
    let last_bbc = state.last_bbc.read().await.clone();
    let last_spotify = state.last_spotify.read().await.clone();
    let resumable = match target {
        ResumeTarget::Bbc => last_bbc.is_some(),
        ResumeTarget::Spotify => last_spotify.is_some(),
    };
    if !resumable {
        return Ok(ResumeProviderOutcome::NothingPlaying { target });
    }

    // Pause the outgoing provider. On the voice path the listen-window duck
    // already did this (harmless no-op here); the /say text and MCP paths
    // have no duck, so this is where their defensive pause happens. See
    // design D4.
    pause_other_provider(state, target).await;

    let outcome = match target {
        ResumeTarget::Bbc => resume_bbc(state, last_bbc.expect("checked above")).await?,
        ResumeTarget::Spotify => {
            resume_spotify(state, last_spotify.expect("checked above")).await?
        }
    };

    // Provider switch + duck override on success. See design D4.
    let provider = match target {
        ResumeTarget::Bbc => Provider::Bbc,
        ResumeTarget::Spotify => Provider::Spotify,
    };
    *state.current_provider.write().await = provider;
    state.conversation.note_provider_playing(provider).await;

    Ok(outcome)
}

/// Defensively pause the *other* provider before resuming `target`. No-op when
/// the other provider has nothing to pause (errors are logged, not
/// propagated).
pub async fn pause_other_provider(state: &Arc<ServerState>, target: ResumeTarget) {
    match target {
        // Resuming BBC → pause Spotify.
        ResumeTarget::Bbc => {
            if state.spotify_client.is_degraded().await.is_none() {
                if let Err(err) = state.spotify_client.pause().await {
                    tracing::debug!(target: "spotify", error = %err, "defensive spotify pause (mcp resume bbc) failed/no-op");
                }
            }
        }
        // Resuming Spotify → pause BBC (mpv via resolver).
        ResumeTarget::Spotify => {
            if let Err(err) = crate::resolve::pause(&state.config).await {
                tracing::debug!(target: "playback_control", error = %err, "defensive bbc pause (mcp resume spotify) failed/no-op");
            }
        }
    }
}

async fn resume_bbc(
    state: &Arc<ServerState>,
    last: crate::server::LastBbc,
) -> Result<ResumeProviderOutcome, PlaybackOpsError> {
    match last.kind {
        BbcContentKind::Live => {
            // Live radio: ALWAYS rejoin the live edge with a fresh resolve —
            // never warm-unpause. A paused live HLS stream sits behind the
            // live edge on the sliding-window master URL; unpausing resumes a
            // position that falls out of the window, so it plays briefly then
            // EOFs to silence (and a subsequent "back to live" can't recover
            // it). Re-resolving starts a fresh, sustainable stream at the live
            // edge. (Resuming *behind* live with the broadcast clock-time would
            // need DVR/shim support — tracked as a follow-up.)
            crate::resolve::play(
                &state.config,
                ContentType::LiveRadio,
                &last.station_or_title,
            )
            .await
            .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;
            Ok(ResumeProviderOutcome::BbcLive {
                station_id: last.station_or_title,
            })
        }
        BbcContentKind::OnDemand => {
            // On-demand: warm-unpause-first (position preserved); cold replay +
            // seek to the stored cursor when the session has died. On-demand
            // streams are seekable, so resuming the exact position is reliable.
            let resolver_state = crate::resolve::playback_state(&state.config).await.ok();
            let state_str = resolver_state
                .as_ref()
                .and_then(|v| v.get("state").and_then(|s| s.as_str()))
                .unwrap_or("idle");
            let warm = matches!(state_str, "paused" | "playing");
            if warm {
                crate::resolve::unpause(&state.config)
                    .await
                    .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;
                return Ok(ResumeProviderOutcome::BbcOnDemand {
                    title: last.station_or_title,
                });
            }
            crate::resolve::play(&state.config, ContentType::Audio, &last.station_or_title)
                .await
                .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;
            // Seek to the stored cursor so the resume lands where the user left
            // off (skip when 0 / unknown — fresh content starts there).
            if let Some(pos) = last.position_s {
                if pos >= 1.0 {
                    use crate::resolve::{seek, SeekMode};
                    seek(&state.config, pos as u32, SeekMode::Absolute)
                        .await
                        .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;
                }
            }
            Ok(ResumeProviderOutcome::BbcOnDemand {
                title: last.station_or_title,
            })
        }
    }
}

async fn resume_spotify(
    state: &Arc<ServerState>,
    last: crate::server::LastSpotify,
) -> Result<ResumeProviderOutcome, PlaybackOpsError> {
    if let Some(reason) = state.spotify_client.is_degraded().await {
        // We have a record but the client can't act — surface the error.
        return Err(PlaybackOpsError::SpotifyUnauthorised(reason));
    }

    // Warm resume first — Connect usually keeps queue + position across a
    // switch. Only NoActiveSession / DeviceNotFound means the session is gone.
    match state.spotify_client.resume().await {
        Ok(()) => return Ok(ResumeProviderOutcome::Spotify { name: last.name }),
        Err(SpotifyError::NoActiveSession) | Err(SpotifyError::DeviceNotFound { .. }) => {
            // Fall through to cold replay.
        }
        Err(other) => return Err(PlaybackOpsError::SpotifyRestartFailed(format!("{other}"))),
    }

    // Cold replay from the recorded context.
    state
        .spotify_client
        .replay_context(&last.uri, &last.kind)
        .await
        .map_err(|err| match err {
            SpotifyError::NoActiveSession => PlaybackOpsError::SpotifyNoActiveSession,
            SpotifyError::Degraded { reason } => PlaybackOpsError::SpotifyUnauthorised(reason),
            SpotifyError::DeviceNotFound { name } => PlaybackOpsError::SpotifyDeviceNotFound(name),
            other => PlaybackOpsError::SpotifyRestartFailed(format!("{other}")),
        })?;
    // Seek to the stored position when we have one (warm resume keeps it for
    // the common case, so this is usually `None` → restart context).
    if let Some(pos_ms) = last.position_ms {
        if let Ok(ms) = u32::try_from(pos_ms) {
            if let Err(err) = state.spotify_client.seek_to_position_ms(ms).await {
                tracing::warn!(target: "spotify", error = %err, "cold replay seek failed; playing from start");
            }
        }
    }
    Ok(ResumeProviderOutcome::Spotify { name: last.name })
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
    use crate::server::{BbcContentKind, LastBbc, LastSpotify, ServerState};
    use crate::spotify::{ContextKind, Provider, SpotifyClient};

    use super::{resume_provider, ResumeProviderOutcome, ResumeTarget};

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
                "radiobox-resume-test-{}.json",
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
                .join(format!("radiobox-resume-test-act-{}", uuid::Uuid::new_v4())),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-resume-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-resume-test-no-token.json"),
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
        ServerState::new(Config {
            resolver_url,
            ..test_config()
        })
        .expect("state")
    }

    async fn spotify_state(
        accounts: &MockServer,
        api: &MockServer,
        dir: &TempDir,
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

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
            })))
            .mount(accounts)
            .await;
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
        let base = ServerState::new(test_config()).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.spotify_client = spotify_client;
        // Start on BBC so we can assert the switch to Spotify on success.
        inner.current_provider = Arc::new(RwLock::new(Provider::Bbc));
        Arc::new(inner)
    }

    // ── BBC ────────────────────────────────────────────────────────────

    /// Warm: /state paused → unpause in place, no /play (position preserved).
    #[tokio::test]
    async fn warm_bbc_unpause_keeps_position_and_switches() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "paused", "title": "The Food Programme"
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/unpause"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "playing"})))
            .expect(1)
            .mount(&resolver)
            .await;
        // A /play call here would be a bug (warm path must not re-resolve).
        Mock::given(method("POST"))
            .and(path("/play"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        *state.current_provider.write().await = Provider::Spotify;
        *state.last_bbc.write().await = Some(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "The Food Programme".to_string(),
            position_s: Some(120.0),
        });

        let outcome = resume_provider(&state, ResumeTarget::Bbc)
            .await
            .expect("ok");
        assert_eq!(
            outcome,
            ResumeProviderOutcome::BbcOnDemand {
                title: "The Food Programme".to_string()
            }
        );
        assert_eq!(*state.current_provider.read().await, Provider::Bbc);
    }

    /// Live: ALWAYS rejoin the live edge via a fresh /play — never warm-unpause
    /// (a paused live HLS stream can't be unpaused → silence). No /unpause.
    #[tokio::test]
    async fn live_resume_rejoins_live_edge_never_unpauses() {
        let resolver = MockServer::start().await;
        // A warm probe / unpause here would be the old buggy behaviour.
        Mock::given(method("POST"))
            .and(path("/unpause"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing", "title": "BBC Radio 4"
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        *state.current_provider.write().await = Provider::Spotify;
        *state.last_bbc.write().await = Some(LastBbc {
            kind: BbcContentKind::Live,
            station_or_title: "bbc_radio_fourfm".to_string(),
            position_s: None,
        });

        let outcome = resume_provider(&state, ResumeTarget::Bbc)
            .await
            .expect("ok");
        assert_eq!(
            outcome,
            ResumeProviderOutcome::BbcLive {
                station_id: "bbc_radio_fourfm".to_string()
            }
        );
        assert_eq!(*state.current_provider.read().await, Provider::Bbc);
    }

    /// Cold: /state idle → re-resolve via /play then absolute /seek to cursor.
    #[tokio::test]
    async fn cold_bbc_on_demand_replays_and_seeks_to_cursor() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "idle"})))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing", "title": "More or Less"
            })))
            .expect(1)
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .and(wiremock::matchers::body_json(json!({"position_s": 300})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        *state.last_bbc.write().await = Some(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            position_s: Some(300.0),
        });

        let outcome = resume_provider(&state, ResumeTarget::Bbc)
            .await
            .expect("ok");
        assert_eq!(
            outcome,
            ResumeProviderOutcome::BbcOnDemand {
                title: "More or Less".to_string()
            }
        );
        assert_eq!(*state.current_provider.read().await, Provider::Bbc);
    }

    /// last_bbc None → NothingPlaying, no resolver playback calls, no switch.
    #[tokio::test]
    async fn bbc_never_played_is_nothing_playing() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/unpause"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        *state.current_provider.write().await = Provider::Spotify;

        let outcome = resume_provider(&state, ResumeTarget::Bbc)
            .await
            .expect("ok");
        assert_eq!(
            outcome,
            ResumeProviderOutcome::NothingPlaying {
                target: ResumeTarget::Bbc
            }
        );
        // No switch on the nothing-playing branch.
        assert_eq!(*state.current_provider.read().await, Provider::Spotify);
    }

    // ── Spotify ────────────────────────────────────────────────────────

    /// Warm: resume() 204 → no replay; provider switches to Spotify.
    #[tokio::test]
    async fn warm_spotify_resume_switches_provider() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;
        // A transfer call would indicate a cold replay — must not happen.
        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&api)
            .await;

        let state = spotify_state(&accounts, &api, &dir).await;
        *state.last_spotify.write().await = Some(LastSpotify {
            uri: "spotify:playlist:PL1".to_string(),
            kind: ContextKind::Playlist,
            name: "Daily Mix 1".to_string(),
            position_ms: None,
        });

        let outcome = resume_provider(&state, ResumeTarget::Spotify)
            .await
            .expect("ok");
        assert_eq!(
            outcome,
            ResumeProviderOutcome::Spotify {
                name: "Daily Mix 1".to_string()
            }
        );
        assert_eq!(*state.current_provider.read().await, Provider::Spotify);
    }

    /// last_spotify None + no active session → NothingPlaying, no switch.
    #[tokio::test]
    async fn spotify_never_played_is_nothing_playing() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        // resume() → 404 → DeviceNotFound → cold path, but last_spotify is None.
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let state = spotify_state(&accounts, &api, &dir).await;
        // last_spotify stays None.

        let outcome = resume_provider(&state, ResumeTarget::Spotify)
            .await
            .expect("ok");
        assert_eq!(
            outcome,
            ResumeProviderOutcome::NothingPlaying {
                target: ResumeTarget::Spotify
            }
        );
        assert_eq!(*state.current_provider.read().await, Provider::Bbc);
    }
}
