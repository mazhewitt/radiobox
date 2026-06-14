use std::sync::Arc;

use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_common::types::ContentType;
use serde_json::{json, Value};

use crate::playback_ops::{
    back_to_live_precheck, back_to_live_seek, restart as playback_restart, skip as playback_skip,
    volume as playback_volume, volume_set as playback_volume_set, BackToLivePrecheck,
    BackToLiveSeekOutcome, RestartOutcome, SkipDirection, SkipOutcome, VolumeOutcome,
};
use crate::resolve::{self, PlaybackEnvelope};
use crate::server::{BbcContentKind, LastBbc, NowPlayingState, ServerState};
use crate::spotify::Provider;

use super::errors::{map_resolve_error, AppError};

pub async fn execute_playback_control(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
) -> Result<Value, AppError> {
    execute_playback_control_with_delta(state, action, None, None).await
}

/// MCP entry that carries optional `delta_s` and `level` payloads. Plain
/// [`execute_playback_control`] delegates here with `None` for both. The
/// voice path's `playback_control_voice_mcp` adapter sets `delta_s` when the
/// action is `SeekRelative`, and `level` when the action is `VolumeSet`.
pub async fn execute_playback_control_with_delta(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
    delta_s: Option<i32>,
    level: Option<u8>,
) -> Result<Value, AppError> {
    let envelope = match action {
        PlaybackControlRequestAction::Pause => resolve::pause(state.config.as_ref())
            .await
            .map_err(|err| map_resolve_error("playback_control", err))?,
        PlaybackControlRequestAction::Stop => resolve::stop(state.config.as_ref())
            .await
            .map_err(|err| map_resolve_error("playback_control", err))?,
        PlaybackControlRequestAction::Resume => {
            let last = state.last_playback.read().await.clone();
            if let Some(title) = last.title.as_deref() {
                let name = title;
                let content_type = match last.tier.as_deref() {
                    Some("tier1") | Some("tier3") => ContentType::Audio,
                    _ => ContentType::LiveRadio,
                };
                resolve::play(state.config.as_ref(), content_type, name)
                    .await
                    .map_err(|err| map_resolve_error("playback_control", err))?
            } else {
                return Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: "no previous playback to resume".to_string(),
                });
            }
        }
        // Next/Previous are provider-aware: Spotify→API skip; BBC→graceful
        // refusal. Route via playback_ops::skip (shared with voice path).
        action @ (PlaybackControlRequestAction::Next | PlaybackControlRequestAction::Previous) => {
            let action_name = match action {
                PlaybackControlRequestAction::Next => "next",
                PlaybackControlRequestAction::Previous => "previous",
                _ => unreachable!(),
            };
            return Ok(dispatch_skip_mcp(state, action, action_name).await?);
        }
        // Restart is provider- and content-kind-aware: Spotify→seek 0;
        // BBC on-demand→resolver seek 0; BBC live→schedule lookup + relative
        // seek. Routes via playback_ops::restart (shared with voice path).
        PlaybackControlRequestAction::Restart => {
            return Ok(dispatch_restart_mcp(state).await?);
        }
        // BackToLive — return to live edge of BBC live radio (no-op for other
        // providers/contexts). MCP path skips the parallel Piper TTS the voice
        // path uses (no TTS service in the MCP envelope).
        PlaybackControlRequestAction::BackToLive => {
            return Ok(dispatch_back_to_live_mcp(state).await?);
        }
        // Volume: both providers route to host ALSA mixer via resolver
        // `/volume/host` (§D9 forbids the Spotify Web API for volume).
        action @ (PlaybackControlRequestAction::VolumeUp
        | PlaybackControlRequestAction::VolumeDown) => {
            let action_name = match action {
                PlaybackControlRequestAction::VolumeUp => "volume_up",
                PlaybackControlRequestAction::VolumeDown => "volume_down",
                _ => unreachable!(),
            };
            // ±8 matches the per-level step of the calibrated absolute scale
            // (level N → 28 + 8 * (N - 1)). Keeps "louder"/"quieter" coherent
            // with `volume <N>` voice commands.
            let delta: i32 = if matches!(action, PlaybackControlRequestAction::VolumeUp) {
                8
            } else {
                -8
            };
            return Ok(dispatch_volume_mcp(state, action_name, delta).await?);
        }
        // SeekRelative — provider- and content-kind-aware time-based seek.
        // Wired through to `playback_ops::seek_relative` in task 9.1.
        PlaybackControlRequestAction::SeekRelative => {
            return Ok(dispatch_seek_relative_mcp(state, delta_s).await?);
        }
        // VolumeSet — absolute host ALSA volume. Both providers route to
        // `/volume/host` (§D9). `level` is the 0–10 user-facing integer.
        PlaybackControlRequestAction::VolumeSet => {
            return Ok(dispatch_volume_set_mcp(state, level).await?);
        }
        // ResumeProvider — provider-named resume. The generic entry carries no
        // `target`; real MCP calls route via `http/tools.rs` directly to
        // `dispatch_resume_provider_mcp` with the target. This arm guards the
        // generic path (returns a missing-target envelope).
        PlaybackControlRequestAction::ResumeProvider => {
            return Ok(dispatch_resume_provider_mcp(state, None).await?);
        }
    };

    let mut current = state.last_playback.write().await;
    update_state_from_envelope(&mut current, &envelope);
    drop(current);
    // Refresh the BBC cold-replay cursor on explicit pause so a later
    // "resume the BBC" after the session dies lands where the user left off.
    if matches!(action, PlaybackControlRequestAction::Pause) {
        refresh_last_bbc_position(state, envelope.position_s).await;
    }
    Ok(serde_json::to_value(envelope).expect("envelope should serialize"))
}

/// Thin MCP adapter for Next/Previous actions.
///
/// Delegates provider routing to `playback_ops::skip`, then maps
/// `SkipOutcome` into the existing JSON envelope shapes and
/// `PlaybackOpsError` into `AppError::PlaybackFailed` using the
/// Display-driven prefix strings engineered onto that enum.
async fn dispatch_skip_mcp(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
    action_name: &'static str,
) -> Result<Value, AppError> {
    let direction = match action {
        PlaybackControlRequestAction::Next => SkipDirection::Next,
        PlaybackControlRequestAction::Previous => SkipDirection::Previous,
        _ => unreachable!("dispatch_skip_mcp called with non-skip action"),
    };

    match playback_skip(state, direction).await {
        Ok(SkipOutcome::SpotifyOk) => Ok(json!({
            "action": action_name,
            "provider": "spotify",
        })),
        Ok(SkipOutcome::BbcNotSupported) => Ok(json!({
            "action": action_name,
            "status": "not_supported_for_provider",
            "provider": "bbc",
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }),
    }
}

/// Thin MCP adapter for Restart action.
///
/// Delegates provider routing and all seek logic to `playback_ops::restart`,
/// then maps `RestartOutcome` into the existing JSON envelope shapes and
/// `PlaybackOpsError` into `AppError::PlaybackFailed` using the
/// Display-driven prefix strings. Spoken confirmations are not surfaced on
/// the MCP path — only the structured `result` JSON is returned.
async fn dispatch_restart_mcp(state: &Arc<ServerState>) -> Result<Value, AppError> {
    match playback_restart(state).await {
        Ok(RestartOutcome::SpotifyOk) => Ok(json!({
            "action": "restart",
            "provider": "spotify",
        })),
        Ok(RestartOutcome::BbcOnDemandOk) => Ok(json!({
            "action": "restart",
            "provider": "bbc",
            "kind": "on_demand",
        })),
        Ok(RestartOutcome::BbcLiveOk {
            rewound_s,
            programme_title,
        }) => Ok(json!({
            "action": "restart",
            "provider": "bbc",
            "kind": "live",
            "rewound_s": rewound_s,
            "programme_title": programme_title,
        })),
        Ok(RestartOutcome::NothingPlaying) => Ok(json!({
            "action": "restart",
            "status": "nothing_playing",
        })),
        Ok(RestartOutcome::ResolverUnavailable) => Ok(json!({
            "action": "restart",
            "status": "resolver_unavailable",
        })),
        Ok(RestartOutcome::ScheduleUnavailable) => Ok(json!({
            "action": "restart",
            "status": "schedule_unavailable",
            "provider": "bbc",
            "kind": "live",
        })),
        Ok(RestartOutcome::RewindOutOfBuffer) => Ok(json!({
            "action": "restart",
            "status": "rewind_out_of_buffer",
            "provider": "bbc",
            "kind": "live",
        })),
        Ok(RestartOutcome::OnDemandSeekFailed) => Ok(json!({
            "action": "restart",
            "status": "seek_failed",
            "provider": "bbc",
            "kind": "on_demand",
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }),
    }
}

/// MCP dispatch for BackToLive. Delegates provider routing and seek to
/// `playback_ops::{back_to_live_precheck, back_to_live_seek}` — sequential,
/// no TTS (MCP returns the structured envelope only).
async fn dispatch_back_to_live_mcp(state: &Arc<ServerState>) -> Result<Value, AppError> {
    match back_to_live_precheck(state).await {
        BackToLivePrecheck::NotApplicableSpotify => {
            return Ok(json!({
                "action": "back_to_live",
                "status": "not_applicable",
                "provider": "spotify",
            }));
        }
        BackToLivePrecheck::ResolverUnavailable => {
            tracing::warn!(target: "playback_control", "resolver state fetch failed during MCP back_to_live");
            return Ok(json!({ "action": "back_to_live", "status": "resolver_unavailable" }));
        }
        BackToLivePrecheck::NothingPlaying => {
            return Ok(json!({ "action": "back_to_live", "status": "nothing_playing" }));
        }
        BackToLivePrecheck::OnDemandNoOp => {
            return Ok(json!({
                "action": "back_to_live",
                "status": "not_applicable",
                "provider": "bbc",
                "kind": "on_demand",
            }));
        }
        BackToLivePrecheck::LiveReady => {
            // Continue to seek below.
        }
    }

    match back_to_live_seek(state).await {
        Ok(BackToLiveSeekOutcome::Ok { swapped }) => Ok(json!({
            "action": "back_to_live",
            "provider": "bbc",
            "kind": "live",
            "swapped": swapped,
        })),
        Ok(BackToLiveSeekOutcome::NothingPlaying) => {
            Ok(json!({ "action": "back_to_live", "status": "nothing_playing" }))
        }
        Ok(BackToLiveSeekOutcome::OutOfBuffer) => {
            Ok(json!({ "action": "back_to_live", "status": "seek_failed" }))
        }
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }),
    }
}

/// MCP dispatch for VolumeUp/VolumeDown. Per §D9 both providers route to
/// the host ALSA mixer via resolver `/volume/host`; envelope reports the
/// `current_provider` for visibility but the underlying call is the same.
///
/// Delegates to `playback_ops::volume`; maps `PlaybackOpsError` to
/// `AppError::PlaybackFailed` using the Display-driven prefix string.
async fn dispatch_volume_mcp(
    state: &Arc<ServerState>,
    action_name: &'static str,
    delta: i32,
) -> Result<Value, AppError> {
    // Read current_provider for envelope labeling only — not for routing.
    let provider = *state.current_provider.read().await;
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };
    match playback_volume(state, delta).await {
        Ok(VolumeOutcome {
            volume_percent,
            clamped,
        }) => Ok(json!({
            "action": action_name,
            "provider": provider_name,
            "volume_percent": volume_percent,
            "clamped": clamped,
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }),
    }
}

/// MCP dispatch for `VolumeSet`. Per §D9 both providers route to the host
/// ALSA mixer via resolver `/volume/host`; envelope reports `current_provider`
/// for visibility. `level` is the 0–10 user-facing integer mapped linearly
/// to 0–100 host percent.
async fn dispatch_volume_set_mcp(
    state: &Arc<ServerState>,
    level: Option<u8>,
) -> Result<Value, AppError> {
    let level = match level {
        Some(l) => l,
        None => {
            return Ok(json!({
                "action": "volume_set",
                "status": "missing_level",
            }));
        }
    };

    if level > 10 {
        return Ok(json!({
            "action": "volume_set",
            "status": "level_out_of_range",
        }));
    }

    // Calibrated mapping for the Pi's Apple-dongle Headphone control (dB-linear,
    // dead zone below ~25%). Level 0 stays at 0% so "volume zero" is true mute.
    let percent = if level == 0 { 0 } else { 28 + 8 * (level - 1) };
    let provider = *state.current_provider.read().await;
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };

    match playback_volume_set(state, percent).await {
        Ok(VolumeOutcome {
            volume_percent,
            clamped,
        }) => Ok(json!({
            "action": "volume_set",
            "provider": provider_name,
            "level": level,
            "volume_percent": volume_percent,
            "clamped": clamped,
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }),
    }
}

/// MCP dispatch for `SeekRelative`. Delegates provider routing and the
/// actual seek to `playback_ops::seek_relative`. Wired up in tasks 5 + 9.
async fn dispatch_seek_relative_mcp(
    state: &Arc<ServerState>,
    delta_s: Option<i32>,
) -> Result<Value, AppError> {
    use crate::playback_ops::{seek_relative, SeekRelativeOutcome};

    let delta = match delta_s {
        Some(d) => d,
        None => {
            return Ok(json!({
                "action": "seek_relative",
                "status": "missing_amount",
            }));
        }
    };

    match seek_relative(state, delta).await {
        Ok(SeekRelativeOutcome::Seeked {
            provider,
            kind,
            delta_s,
            position_s,
        }) => Ok(json!({
            "action": "seek_relative",
            "status": "seeked",
            "provider": provider,
            "kind": kind,
            "delta_s": delta_s,
            "position_s": position_s,
        })),
        Ok(SeekRelativeOutcome::ClampedEnd {
            provider,
            kind,
            delta_s,
            position_s,
        }) => Ok(json!({
            "action": "seek_relative",
            "status": "clamped_end",
            "provider": provider,
            "kind": kind,
            "delta_s": delta_s,
            "position_s": position_s,
        })),
        Ok(SeekRelativeOutcome::ClampedBegin {
            provider,
            kind,
            delta_s,
            position_s,
        }) => Ok(json!({
            "action": "seek_relative",
            "status": "clamped_begin",
            "provider": provider,
            "kind": kind,
            "delta_s": delta_s,
            "position_s": position_s,
        })),
        Ok(SeekRelativeOutcome::AtLiveEdge { delta_s }) => Ok(json!({
            "action": "seek_relative",
            "status": "at_live_edge",
            "provider": "bbc",
            "kind": "live",
            "delta_s": delta_s,
        })),
        Ok(SeekRelativeOutcome::SwappedToLive { delta_s }) => Ok(json!({
            "action": "seek_relative",
            "status": "swapped_to_live",
            "provider": "bbc",
            "kind": "live",
            "delta_s": delta_s,
        })),
        Ok(SeekRelativeOutcome::RewindOutOfBuffer { delta_s }) => Ok(json!({
            "action": "seek_relative",
            "status": "rewind_out_of_buffer",
            "provider": "bbc",
            "kind": "live",
            "delta_s": delta_s,
        })),
        Ok(SeekRelativeOutcome::NothingPlaying) => Ok(json!({
            "action": "seek_relative",
            "status": "nothing_playing",
        })),
        Ok(SeekRelativeOutcome::ResolverUnavailable) => Ok(json!({
            "action": "seek_relative",
            "status": "resolver_unavailable",
        })),
        Ok(SeekRelativeOutcome::MissingAmount) => Ok(json!({
            "action": "seek_relative",
            "status": "missing_amount",
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }),
    }
}

pub async fn record_playback_envelope(
    state: &Arc<ServerState>,
    tool: &str,
    envelope: &PlaybackEnvelope,
) {
    let mut current = state.last_playback.write().await;
    current.state = envelope.state.clone();
    current.source = envelope.source.clone();
    current.tool = Some(tool.to_string());
    current.title = envelope.title.clone();
    current.tier = envelope.tier.clone();
    current.playback_target = None;
    current.media_time = envelope.position_s;
    current.duration = envelope.duration_s;
}

/// Record per-provider BBC memory on a successful play. The sole basis for
/// the provider-named-resume "nothing playing on the BBC" decision and the
/// cold-replay target. Live plays store `None` position (cold replay rejoins
/// live); on-demand stores the play-start position (0), refreshed on pause
/// by [`refresh_last_bbc_position`]. See `provider-named-resume` design D1.
/// MCP dispatch for `ResumeProvider` (provider-named resume). Maps the
/// common-crate `ResumeProviderTarget` onto the voice `ResumeTarget`, calls
/// the shared `playback_ops::resume_provider` core (which defensively pauses
/// the outgoing provider — there is no listen-window duck on the MCP path),
/// and renders the structured outcome. See `provider-named-resume` task 6.
pub(crate) async fn dispatch_resume_provider_mcp(
    state: &Arc<ServerState>,
    target: Option<radiobox_common::tool_schemas::ResumeProviderTarget>,
) -> Result<Value, AppError> {
    use radiobox_common::tool_schemas::ResumeProviderTarget;
    use radiobox_voice::ResumeTarget;

    let rt = match target {
        Some(ResumeProviderTarget::Bbc) => ResumeTarget::Bbc,
        Some(ResumeProviderTarget::Spotify) => ResumeTarget::Spotify,
        None => {
            return Ok(json!({
                "action": "resume_provider",
                "status": "missing_target",
            }))
        }
    };
    let target_name = match rt {
        ResumeTarget::Bbc => "bbc",
        ResumeTarget::Spotify => "spotify",
    };

    match crate::playback_ops::resume_provider(state, rt).await {
        Ok(outcome) => {
            use crate::playback_ops::ResumeProviderOutcome;
            let mut env = json!({ "action": "resume_provider", "target": target_name });
            match outcome {
                ResumeProviderOutcome::BbcLive { station_id } => {
                    env["outcome"] = json!("bbc_live");
                    env["station_id"] = json!(station_id);
                }
                ResumeProviderOutcome::BbcOnDemand { title } => {
                    env["outcome"] = json!("bbc_on_demand");
                    env["title"] = json!(title);
                }
                ResumeProviderOutcome::Spotify { name } => {
                    env["outcome"] = json!("spotify");
                    env["name"] = json!(name);
                }
                ResumeProviderOutcome::NothingPlaying { .. } => {
                    env["outcome"] = json!("nothing_playing");
                    env["status"] = json!("nothing_playing");
                }
            }
            Ok(env)
        }
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }),
    }
}

pub async fn record_last_bbc(
    state: &Arc<ServerState>,
    content_type: &ContentType,
    name: &str,
    envelope: &PlaybackEnvelope,
) {
    let (kind, station_or_title, position_s) = match content_type {
        ContentType::LiveRadio => (BbcContentKind::Live, name.to_string(), None),
        _ => (
            BbcContentKind::OnDemand,
            envelope.title.clone().unwrap_or_else(|| name.to_string()),
            Some(envelope.position_s.unwrap_or(0.0)),
        ),
    };
    *state.last_bbc.write().await = Some(LastBbc {
        kind,
        station_or_title,
        position_s,
    });
}

/// Refresh the stored on-demand BBC cursor when BBC is paused (listen-duck
/// or explicit pause), so a later cold "resume the BBC" lands where the user
/// left off. No-op for live memory (cold live replay rejoins live) or when
/// the resolver did not report a position.
pub async fn refresh_last_bbc_position(state: &Arc<ServerState>, position_s: Option<f64>) {
    let Some(pos) = position_s else { return };
    let mut guard = state.last_bbc.write().await;
    if let Some(last) = guard.as_mut() {
        if last.kind == BbcContentKind::OnDemand {
            last.position_s = Some(pos);
        }
    }
}

fn update_state_from_envelope(current: &mut NowPlayingState, envelope: &PlaybackEnvelope) {
    current.state = envelope.state.clone();
    current.media_time = envelope.position_s;
    current.duration = envelope.duration_s;
    current.source = envelope.source.clone().or_else(|| current.source.clone());
    current.title = envelope.title.clone().or_else(|| current.title.clone());
    current.tier = envelope.tier.clone();
}

#[cfg(test)]
mod skip_mcp_tests {
    //! MCP-adapter tests for `dispatch_skip_mcp`. These guard the JSON
    //! envelope shapes and the `AppError::PlaybackFailed.message` prefix
    //! strings that downstream MCP clients depend on. The provider-routing
    //! logic itself is covered in `crate::playback_ops::skip::tests` — these
    //! tests only assert the adapter's wrapping.
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path, path_regex, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;
    use crate::spotify::{Provider, SpotifyClient};

    use super::super::errors::AppError;
    use super::{dispatch_skip_mcp, PlaybackControlRequestAction};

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
                "radiobox-skip-mcp-test-{}.json",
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
                "radiobox-skip-mcp-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-skip-mcp-test-prefs-{}.json",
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
                "/tmp/radiobox-skip-mcp-test-no-token.json",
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
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn bbc_state() -> Arc<ServerState> {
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
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        Arc::new(inner)
    }

    #[tokio::test]
    async fn bbc_next_envelope_shape() {
        let state = bbc_state();
        let value = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
            .await
            .expect("BBC skip refusal is Ok");
        assert_eq!(value["action"], "next");
        assert_eq!(value["status"], "not_supported_for_provider");
        assert_eq!(value["provider"], "bbc");
    }

    #[tokio::test]
    async fn bbc_previous_envelope_shape() {
        let state = bbc_state();
        let value = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Previous, "previous")
            .await
            .expect("BBC skip refusal is Ok");
        assert_eq!(value["action"], "previous");
        assert_eq!(value["status"], "not_supported_for_provider");
        assert_eq!(value["provider"], "bbc");
    }

    #[tokio::test]
    async fn spotify_next_envelope_shape() {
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
        let value = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
            .await
            .expect("Spotify success");
        assert_eq!(value["action"], "next");
        assert_eq!(value["provider"], "spotify");
        // No "status" field on success envelopes.
        assert!(value.get("status").is_none());
    }

    /// `PlaybackOpsError::SpotifyNoActiveSession` → `AppError::PlaybackFailed`
    /// with the exact `spotify_no_active_session:` prefix.
    #[tokio::test]
    async fn spotify_no_active_session_preserves_prefix() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // 404 → SpotifyError::NoActiveSession → PlaybackOpsError::SpotifyNoActiveSession.
        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let err = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
            .await
            .expect_err("404 should produce PlaybackFailed");
        match err {
            AppError::PlaybackFailed { tool, message } => {
                assert_eq!(tool.as_deref(), Some("playback_control"));
                assert!(
                    message.starts_with("spotify_no_active_session: "),
                    "message must preserve prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }

    /// Degraded Spotify (missing token) → `spotify_unauthorised:` prefix.
    #[tokio::test]
    async fn spotify_degraded_preserves_unauthorised_prefix() {
        let base = ServerState::new(test_config()).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        let state = Arc::new(inner);

        let err = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
            .await
            .expect_err("degraded Spotify must error");
        match err {
            AppError::PlaybackFailed { message, .. } => {
                assert!(
                    message.starts_with("spotify_unauthorised: "),
                    "message must preserve prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }

    /// Spotify 5xx → `spotify_skip_failed:` prefix.
    #[tokio::test]
    async fn spotify_5xx_preserves_skip_failed_prefix() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let err = dispatch_skip_mcp(&state, PlaybackControlRequestAction::Next, "next")
            .await
            .expect_err("5xx must produce PlaybackFailed");
        match err {
            AppError::PlaybackFailed { message, .. } => {
                assert!(
                    message.starts_with("spotify_skip_failed: "),
                    "message must preserve prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod volume_mcp_tests {
    //! MCP-adapter tests for `dispatch_volume_mcp`. Guard the JSON envelope
    //! shapes and `AppError::PlaybackFailed.message` prefix strings.
    //! Provider-routing logic is covered in `crate::playback_ops::volume::tests`
    //! — these tests only assert the adapter's wrapping.
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;
    use crate::spotify::{Provider, SpotifyClient};

    use super::super::errors::AppError;
    use super::{dispatch_volume_mcp, execute_playback_control_with_delta};
    use radiobox_common::tool_schemas::PlaybackControlRequestAction;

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
                "radiobox-vol-mcp-test-{}.json",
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
                "radiobox-vol-mcp-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-vol-mcp-test-prefs-{}.json",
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
                "/tmp/radiobox-vol-mcp-test-no-token.json",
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
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn bbc_state_with_resolver(resolver_url: String) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
    }

    async fn spotify_state_with_resolver(
        dir: &TempDir,
        accounts: &MockServer,
        resolver_url: String,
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
                "access_token": "AT",
                "refresh_token": "RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(accounts)
            .await;

        let spotify_client = Arc::new(
            SpotifyClient::from_token_file(token_path)
                .with_endpoints(accounts.uri(), "http://127.0.0.1:9".to_string()),
        );

        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.spotify_client = spotify_client;
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        Arc::new(inner)
    }

    /// BBC provider: envelope shape has `provider: "bbc"` and correct fields.
    #[tokio::test]
    async fn bbc_volume_up_envelope_shape() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 55,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_volume_mcp(&state, "volume_up", 10)
            .await
            .expect("BBC volume up should succeed");

        assert_eq!(value["action"], "volume_up");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["volume_percent"], 55u64);
        assert_eq!(value["clamped"], false);
    }

    /// Spotify provider: `current_provider=Spotify` → envelope labels `provider: "spotify"`.
    /// No Spotify Web API call is made; volume goes through resolver (§D9).
    #[tokio::test]
    async fn spotify_volume_up_envelope_shape() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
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

        let state = spotify_state_with_resolver(&dir, &accounts, resolver.uri()).await;
        let value = dispatch_volume_mcp(&state, "volume_up", 10)
            .await
            .expect("Spotify volume up should succeed");

        assert_eq!(value["action"], "volume_up");
        assert_eq!(value["provider"], "spotify");
        assert_eq!(value["volume_percent"], 70u64);
        assert_eq!(value["clamped"], false);
    }

    /// VolumeUp/VolumeDown step size must match the per-user-level step of the
    /// calibrated absolute scale (8 amixer-% per level). Verified via the public
    /// `execute_playback_control_with_delta` path so the literal in the dispatch
    /// switch is what's actually exercised.
    #[tokio::test]
    async fn volume_up_and_down_post_delta_eight_percent() {
        for (action, expected_delta, returned_percent) in [
            (PlaybackControlRequestAction::VolumeUp, 8i32, 68u64),
            (PlaybackControlRequestAction::VolumeDown, -8i32, 52u64),
        ] {
            let resolver = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/volume/host"))
                .and(wiremock::matchers::body_json(
                    json!({ "delta_percent": expected_delta }),
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "volume_percent": returned_percent,
                    "clamped": false,
                })))
                .expect(1)
                .mount(&resolver)
                .await;

            let state = bbc_state_with_resolver(resolver.uri());
            let value = execute_playback_control_with_delta(&state, action, None, None)
                .await
                .unwrap_or_else(|e| panic!("{action:?} should succeed, got: {e:?}"));

            let expected_action = if expected_delta > 0 {
                "volume_up"
            } else {
                "volume_down"
            };
            assert_eq!(value["action"], expected_action);
            assert_eq!(value["volume_percent"], returned_percent);
        }
    }

    /// Resolver 5xx → `AppError::PlaybackFailed` with `resolver_volume_failed:` prefix.
    #[tokio::test]
    async fn resolver_5xx_maps_to_playback_failed_with_prefix() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let err = dispatch_volume_mcp(&state, "volume_up", 10)
            .await
            .expect_err("5xx should produce PlaybackFailed");

        match err {
            AppError::PlaybackFailed { tool, message } => {
                assert_eq!(tool.as_deref(), Some("playback_control"));
                assert!(
                    message.starts_with("resolver_volume_failed: "),
                    "message must have resolver_volume_failed: prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod back_to_live_mcp_tests {
    //! MCP-adapter tests for `dispatch_back_to_live_mcp`. Guard the JSON
    //! envelope shapes and `AppError::PlaybackFailed.message` prefix strings.
    //! Provider-routing logic is covered in `crate::playback_ops::back_to_live::tests`
    //! — these tests only assert the adapter's wrapping.
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;
    use crate::spotify::{Provider, SpotifyClient};

    use super::super::errors::AppError;
    use super::dispatch_back_to_live_mcp;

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
                "radiobox-btl-mcp-test-{}.json",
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
                "radiobox-btl-mcp-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-btl-mcp-test-prefs-{}.json",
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
                "/tmp/radiobox-btl-mcp-test-no-token.json",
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
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn bbc_state() -> Arc<ServerState> {
        ServerState::new(test_config()).expect("state")
    }

    fn bbc_state_with_resolver(resolver_url: String) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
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
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        Arc::new(inner)
    }

    /// Spotify provider → not_applicable envelope.
    #[tokio::test]
    async fn spotify_returns_not_applicable_envelope() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        let state = spotify_state(&dir, &accounts, &api).await;

        let value = dispatch_back_to_live_mcp(&state)
            .await
            .expect("Spotify refusal is Ok");

        assert_eq!(value["action"], "back_to_live");
        assert_eq!(value["status"], "not_applicable");
        assert_eq!(value["provider"], "spotify");
    }

    /// BBC + resolver unreachable → resolver_unavailable envelope.
    #[tokio::test]
    async fn resolver_unreachable_returns_resolver_unavailable_envelope() {
        // Port 1: privileged/closed → connection refused immediately.
        let state = bbc_state_with_resolver("http://127.0.0.1:1".to_string());

        let value = dispatch_back_to_live_mcp(&state)
            .await
            .expect("unreachable resolver is Ok(resolver_unavailable)");

        assert_eq!(value["action"], "back_to_live");
        assert_eq!(value["status"], "resolver_unavailable");
    }

    /// BBC + resolver idle → nothing_playing envelope.
    #[tokio::test]
    async fn bbc_idle_returns_nothing_playing_envelope() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_back_to_live_mcp(&state)
            .await
            .expect("idle is Ok(nothing_playing)");

        assert_eq!(value["action"], "back_to_live");
        assert_eq!(value["status"], "nothing_playing");
    }

    /// BBC + on-demand (no stationId) → not_applicable/on_demand envelope.
    #[tokio::test]
    async fn bbc_on_demand_returns_not_applicable_on_demand_envelope() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_back_to_live_mcp(&state)
            .await
            .expect("on-demand is Ok(not_applicable)");

        assert_eq!(value["action"], "back_to_live");
        assert_eq!(value["status"], "not_applicable");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "on_demand");
    }

    /// BBC live + seek ok → success envelope with provider/kind/swapped.
    #[tokio::test]
    async fn bbc_live_seek_ok_returns_success_envelope() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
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

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_back_to_live_mcp(&state)
            .await
            .expect("live seek should succeed");

        assert_eq!(value["action"], "back_to_live");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "live");
        assert_eq!(value["swapped"], true);
        // No status field on success.
        assert!(value.get("status").is_none());
    }

    /// BBC live + seek 5xx → `AppError::PlaybackFailed` with `resolver_seek_failed:` prefix.
    #[tokio::test]
    async fn bbc_live_seek_5xx_returns_resolver_seek_failed_prefix() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let err = dispatch_back_to_live_mcp(&state)
            .await
            .expect_err("5xx seek must produce PlaybackFailed");

        match err {
            AppError::PlaybackFailed { tool, message } => {
                assert_eq!(tool.as_deref(), Some("playback_control"));
                assert!(
                    message.starts_with("resolver_seek_failed: "),
                    "message must have resolver_seek_failed: prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }

    /// MCP path never fires TTS. Since tts_enabled=false in test_config,
    /// tts_client is None, and dispatch_confirmation returns None immediately.
    /// We assert via bbc_state() (no tts server) — the test simply completing
    /// without panic proves no TTS HTTP call was attempted.
    #[tokio::test]
    async fn mcp_back_to_live_never_fires_tts() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "mode": "live_edge",
                "swapped": false,
            })))
            .mount(&resolver)
            .await;

        // tts_url points at a closed port. If any TTS call were made it would
        // fail at the network layer; tts_enabled=false means no call is made.
        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_back_to_live_mcp(&state)
            .await
            .expect("MCP live seek should succeed without TTS");

        assert_eq!(value["action"], "back_to_live");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "live");
        assert_eq!(value["swapped"], false);
        // No tts field in MCP response — MCP path never sets it.
        assert!(
            value.get("tts").is_none(),
            "MCP response must not have tts field"
        );
    }
}

#[cfg(test)]
mod restart_mcp_tests {
    //! MCP-adapter tests for `dispatch_restart_mcp`. Guard the JSON envelope
    //! shapes and `AppError::PlaybackFailed.message` prefix strings that
    //! downstream MCP clients depend on. Provider-routing logic is covered in
    //! `crate::playback_ops::restart::tests` — these tests only assert the
    //! adapter's wrapping.
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::resolve::Programme;
    use crate::server::ServerState;
    use crate::spotify::{Provider, SpotifyClient};

    use super::super::errors::AppError;
    use super::dispatch_restart_mcp;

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
                "radiobox-restart-mcp-test-{}.json",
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
                "radiobox-restart-mcp-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-restart-mcp-test-prefs-{}.json",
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
                "/tmp/radiobox-restart-mcp-test-no-token.json",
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
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn bbc_state_with_resolver(resolver_url: String) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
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
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        Arc::new(inner)
    }

    /// Pre-populate the schedule cache with a programme covering now.
    async fn prepopulate_today_with_current_programme(
        state: &Arc<ServerState>,
        station_id: &str,
        programme_title: &str,
    ) {
        use crate::resolve::Schedule;
        let now = chrono::Utc::now();
        let today = now.date_naive();
        let programme = Programme {
            pid: "m000test".to_string(),
            title: programme_title.to_string(),
            start_time: now - chrono::Duration::minutes(10),
            end_time: now + chrono::Duration::minutes(50),
        };
        let sched = Schedule {
            programmes: vec![programme],
        };
        let mut cache = state.schedule_cache.write().await;
        cache.insert(station_id.to_string(), today, sched);
    }

    // ── Spotify success ───────────────────────────────────────────────────────

    /// Spotify seek ok → `{"action":"restart","provider":"spotify"}`.
    #[tokio::test]
    async fn spotify_ok_envelope_shape() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let value = dispatch_restart_mcp(&state)
            .await
            .expect("Spotify restart should succeed");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["provider"], "spotify");
        assert!(value.get("status").is_none(), "no status on success");
    }

    // ── BBC on-demand success ─────────────────────────────────────────────────

    /// BBC on-demand seek ok → `{"action":"restart","provider":"bbc","kind":"on_demand"}`.
    #[tokio::test]
    async fn bbc_on_demand_ok_envelope_shape() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "position_s": 0,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_restart_mcp(&state)
            .await
            .expect("BBC on-demand restart should succeed");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "on_demand");
        assert!(value.get("status").is_none(), "no status on success");
    }

    /// On-demand OutOfBuffer (resolver returns `ok:false` for malformed
    /// absolute seek) → `OnDemandSeekFailed` outcome → envelope with
    /// `"status":"seek_failed"`, `"provider":"bbc"`, `"kind":"on_demand"`.
    #[tokio::test]
    async fn bbc_on_demand_seek_failed_envelope_shape() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": { "buffered_s": 1800 }
            })))
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_restart_mcp(&state)
            .await
            .expect("on-demand seek_failed is Ok JSON, not AppError");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["status"], "seek_failed");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "on_demand");
    }

    // ── BBC live success ──────────────────────────────────────────────────────

    /// BBC live seek ok → envelope includes `rewound_s` and `programme_title`.
    #[tokio::test]
    async fn bbc_live_ok_envelope_shape() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "rewound_s": 600,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

        let value = dispatch_restart_mcp(&state)
            .await
            .expect("BBC live restart should succeed");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "live");
        assert_eq!(value["rewound_s"], 600u64);
        assert_eq!(value["programme_title"], "PM");
        assert!(value.get("status").is_none(), "no status on success");
    }

    // ── Refusal envelopes ─────────────────────────────────────────────────────

    /// Idle state → `{"action":"restart","status":"nothing_playing"}`.
    #[tokio::test]
    async fn bbc_idle_returns_nothing_playing_envelope() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_restart_mcp(&state)
            .await
            .expect("idle is Ok(nothing_playing)");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["status"], "nothing_playing");
    }

    /// Resolver unreachable → `{"action":"restart","status":"resolver_unavailable"}`.
    #[tokio::test]
    async fn resolver_unreachable_returns_resolver_unavailable_envelope() {
        let state = bbc_state_with_resolver("http://127.0.0.1:1".to_string());
        let value = dispatch_restart_mcp(&state)
            .await
            .expect("unreachable resolver is Ok(resolver_unavailable)");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["status"], "resolver_unavailable");
    }

    /// Schedule fetch 503 → `{"action":"restart","status":"schedule_unavailable","provider":"bbc","kind":"live"}`.
    #[tokio::test]
    async fn schedule_unavailable_envelope_shape() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(503).set_body_string("vpn unavailable"))
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = dispatch_restart_mcp(&state)
            .await
            .expect("schedule fail is Ok(schedule_unavailable)");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["status"], "schedule_unavailable");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "live");
    }

    /// Live seek out-of-buffer → `{"action":"restart","status":"rewind_out_of_buffer","provider":"bbc","kind":"live"}`.
    #[tokio::test]
    async fn rewind_out_of_buffer_envelope_shape() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": { "kind": "seek_out_of_buffer", "buffered_s": 2000 },
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

        let value = dispatch_restart_mcp(&state)
            .await
            .expect("out-of-buffer is Ok(rewind_out_of_buffer)");

        assert_eq!(value["action"], "restart");
        assert_eq!(value["status"], "rewind_out_of_buffer");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["kind"], "live");
    }

    // ── Error prefix preservation ─────────────────────────────────────────────

    /// Degraded Spotify → `AppError::PlaybackFailed` with `spotify_unauthorised:` prefix.
    #[tokio::test]
    async fn spotify_degraded_preserves_unauthorised_prefix() {
        let base = ServerState::new(test_config()).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        let state = Arc::new(inner);

        let err = dispatch_restart_mcp(&state)
            .await
            .expect_err("degraded Spotify must error");
        match err {
            AppError::PlaybackFailed { tool, message } => {
                assert_eq!(tool.as_deref(), Some("playback_control"));
                assert!(
                    message.starts_with("spotify_unauthorised: "),
                    "message must preserve prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }

    /// Spotify 500 → `AppError::PlaybackFailed` with `spotify_restart_failed:` prefix.
    #[tokio::test]
    async fn spotify_5xx_preserves_restart_failed_prefix() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let err = dispatch_restart_mcp(&state)
            .await
            .expect_err("Spotify 5xx must error");
        match err {
            AppError::PlaybackFailed { message, .. } => {
                assert!(
                    message.starts_with("spotify_restart_failed: "),
                    "message must preserve prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }

    /// BBC live seek 500 → `AppError::PlaybackFailed` with `resolver_seek_failed:` prefix.
    #[tokio::test]
    async fn bbc_live_seek_5xx_preserves_resolver_seek_failed_prefix() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

        let err = dispatch_restart_mcp(&state)
            .await
            .expect_err("5xx seek must produce PlaybackFailed");
        match err {
            AppError::PlaybackFailed { tool, message } => {
                assert_eq!(tool.as_deref(), Some("playback_control"));
                assert!(
                    message.starts_with("resolver_seek_failed: "),
                    "message must have resolver_seek_failed: prefix, got: {message}"
                );
            }
            other => panic!("expected PlaybackFailed, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod playback_ops_error_to_app_error_mapping {
    //! Task 10.1: error-string preservation gate. Guards the MCP envelope
    //! contract — every `PlaybackOpsError` variant maps through the single
    //! `Err(err) => AppError::PlaybackFailed { message: err.to_string() }`
    //! arm in each `dispatch_*_mcp` adapter, and the resulting message must
    //! preserve the exact prefix strings downstream MCP clients depend on.
    //!
    //! This test exercises the conversion contract directly without going
    //! through a full adapter call. The per-verb MCP test modules above
    //! (`skip_mcp_tests`, `volume_mcp_tests`, `restart_mcp_tests`) cover the
    //! end-to-end adapter pipeline for the variants reachable from each verb;
    //! this test additionally covers `SpotifyDeviceNotFound` (currently
    //! unreachable from any verb's Spotify path — `next`/`previous`/
    //! `restart_track` all map 404 to `NoActiveSession` — but the variant
    //! exists for future-proofing).
    use crate::playback_ops::PlaybackOpsError;

    use super::super::errors::AppError;

    fn map(err: PlaybackOpsError) -> AppError {
        AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        }
    }

    #[test]
    fn every_variant_preserves_its_mcp_contract_prefix() {
        let cases: Vec<(PlaybackOpsError, &str)> = vec![
            (
                PlaybackOpsError::SpotifyUnauthorised("token expired".into()),
                "spotify_unauthorised: token expired",
            ),
            (
                PlaybackOpsError::SpotifyNoActiveSession,
                "spotify_no_active_session: no active playback session",
            ),
            (
                PlaybackOpsError::SpotifyDeviceNotFound("device not found: kitchen".into()),
                "spotify_device_not_found: device not found: kitchen",
            ),
            (
                PlaybackOpsError::SpotifySkipFailed("429 rate limited".into()),
                "spotify_skip_failed: 429 rate limited",
            ),
            (
                PlaybackOpsError::SpotifyRestartFailed("500 internal".into()),
                "spotify_restart_failed: 500 internal",
            ),
            (
                PlaybackOpsError::ResolverSeekFailed("connection refused".into()),
                "resolver_seek_failed: connection refused",
            ),
            (
                PlaybackOpsError::ResolverVolumeFailed("timeout".into()),
                "resolver_volume_failed: timeout",
            ),
        ];
        for (err, expected) in cases {
            let err_label = format!("{err:?}");
            match map(err) {
                AppError::PlaybackFailed { tool, message } => {
                    assert_eq!(tool.as_deref(), Some("playback_control"));
                    assert_eq!(
                        message, expected,
                        "MCP message must equal Display string for {err_label}"
                    );
                }
                other => panic!("expected PlaybackFailed for {err_label}, got {other:?}"),
            }
        }
    }
}

#[cfg(test)]
mod volume_set_mcp_tests {
    //! MCP-adapter tests for `dispatch_volume_set_mcp`. Guard the JSON envelope
    //! shapes for the three key cases: BBC happy, out-of-range, missing level.
    use std::sync::Arc;

    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;

    use super::{execute_playback_control_with_delta, PlaybackControlRequestAction};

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
                "radiobox-vol-set-mcp-test-{}.json",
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
                "radiobox-vol-set-mcp-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-vol-set-mcp-test-prefs-{}.json",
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
                "/tmp/radiobox-vol-set-mcp-test-no-token.json",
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
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn bbc_state_with_resolver(resolver_url: String) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
    }

    /// BBC happy: envelope shape carries action/provider/level/volume_percent/clamped.
    /// Body→percent mapping itself is covered by `volume_set_calibrated_table_…`.
    #[tokio::test]
    async fn bbc_volume_set_happy_envelope_shape() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 60,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = execute_playback_control_with_delta(
            &state,
            PlaybackControlRequestAction::VolumeSet,
            None,
            Some(5),
        )
        .await
        .expect("BBC volume set should succeed");

        assert_eq!(value["action"], "volume_set");
        assert_eq!(value["provider"], "bbc");
        assert_eq!(value["level"], 5u64);
        assert_eq!(value["volume_percent"], 60u64);
        assert_eq!(value["clamped"], false);
    }

    /// Boundary: level=0 → POST `{ "absolute_percent": 0 }` (spec scenario "Set volume 0 lands at 0%").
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

        let state = bbc_state_with_resolver(resolver.uri());
        let value = execute_playback_control_with_delta(
            &state,
            PlaybackControlRequestAction::VolumeSet,
            None,
            Some(0),
        )
        .await
        .expect("BBC volume set 0 should succeed");

        assert_eq!(value["level"], 0u64);
        assert_eq!(value["volume_percent"], 0u64);
    }

    /// Boundary: level=10 → POST `{ "absolute_percent": 100 }` (spec scenario "Set volume 10 lands at 100%").
    #[tokio::test]
    async fn bbc_volume_set_level_ten_posts_absolute_percent_hundred() {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(wiremock::matchers::body_json(
                json!({ "absolute_percent": 100 }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": 100,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = execute_playback_control_with_delta(
            &state,
            PlaybackControlRequestAction::VolumeSet,
            None,
            Some(10),
        )
        .await
        .expect("BBC volume set 10 should succeed");

        assert_eq!(value["level"], 10u64);
        assert_eq!(value["volume_percent"], 100u64);
    }

    /// Out-of-range: level=12 → `status: "level_out_of_range"`, no resolver call.
    #[tokio::test]
    async fn volume_set_out_of_range_returns_status_without_resolver_call() {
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

        let state = bbc_state_with_resolver(resolver.uri());
        let value = execute_playback_control_with_delta(
            &state,
            PlaybackControlRequestAction::VolumeSet,
            None,
            Some(12),
        )
        .await
        .expect("out-of-range is Ok (graceful)");

        assert_eq!(value["action"], "volume_set");
        assert_eq!(value["status"], "level_out_of_range");
    }

    /// Volume-scale calibration: each user-level 0..=10 must POST the
    /// calibrated amixer `absolute_percent` per the table below.
    ///
    /// Mapping is hard-coded: level 0 → 0% (true mute); level N ∈ 1..=10
    /// → 28 + 8 * (N - 1). Pi's Apple-dongle Headphone control is dB-linear
    /// with a dead zone below ~25%; this puts family-comfort at level 5
    /// (~60% / -24 dB) and keeps level 1 audibly on (~28% / -44 dB).
    #[tokio::test]
    async fn volume_set_calibrated_table_maps_levels_to_amixer_percent() {
        let table: [(u8, u8); 11] = [
            (0, 0),
            (1, 28),
            (2, 36),
            (3, 44),
            (4, 52),
            (5, 60),
            (6, 68),
            (7, 76),
            (8, 84),
            (9, 92),
            (10, 100),
        ];

        for (level, expected_percent) in table {
            let resolver = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/volume/host"))
                .and(wiremock::matchers::body_json(
                    json!({ "absolute_percent": expected_percent }),
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "volume_percent": expected_percent,
                    "clamped": false,
                })))
                .expect(1)
                .mount(&resolver)
                .await;

            let state = bbc_state_with_resolver(resolver.uri());
            let value = execute_playback_control_with_delta(
                &state,
                PlaybackControlRequestAction::VolumeSet,
                None,
                Some(level),
            )
            .await
            .unwrap_or_else(|e| panic!("volume_set level={level} should succeed, got: {e:?}"));

            assert_eq!(
                value["level"], level as u64,
                "envelope level mismatch for input level={level}"
            );
            assert_eq!(
                value["volume_percent"], expected_percent as u64,
                "envelope volume_percent mismatch for input level={level}"
            );
        }
    }

    /// Missing level: level=None → `status: "missing_level"`, no resolver call.
    #[tokio::test]
    async fn volume_set_missing_level_returns_status_without_resolver_call() {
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

        let state = bbc_state_with_resolver(resolver.uri());
        let value = execute_playback_control_with_delta(
            &state,
            PlaybackControlRequestAction::VolumeSet,
            None,
            None,
        )
        .await
        .expect("missing level is Ok (graceful)");

        assert_eq!(value["action"], "volume_set");
        assert_eq!(value["status"], "missing_level");
    }
}

#[cfg(test)]
mod last_bbc_memory_tests {
    //! Unit tests for per-provider BBC memory recording (provider-named-resume
    //! task 2.5). Exercises the shared `record_last_bbc` / `refresh_last_bbc_position`
    //! recorders and the boot-empty invariant. The Spotify recorder is exercised
    //! by `skills::spotify` play tests; the boot-None invariant covers both.
    use std::sync::Arc;

    use crate::config::{AsrFallback, Config};
    use crate::resolve::PlaybackEnvelope;
    use crate::server::{BbcContentKind, ServerState};
    use radiobox_common::types::ContentType;

    use super::{record_last_bbc, refresh_last_bbc_position};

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
                "radiobox-lastbbc-test-{}.json",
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
                "radiobox-lastbbc-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-lastbbc-test-prefs-{}.json",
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
                "/tmp/radiobox-lastbbc-test-no-token.json",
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
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn envelope(title: Option<&str>, position_s: Option<f64>) -> PlaybackEnvelope {
        PlaybackEnvelope {
            state: "playing".to_string(),
            title: title.map(ToString::to_string),
            tier: None,
            source: None,
            position_s,
            duration_s: None,
            started_at: None,
            error: None,
        }
    }

    #[tokio::test]
    async fn boot_leaves_both_memories_empty() {
        let state = ServerState::new(test_config()).expect("state");
        assert!(state.last_bbc.read().await.is_none());
        assert!(state.last_spotify.read().await.is_none());
    }

    #[tokio::test]
    async fn live_play_records_station_with_no_cursor() {
        let state = ServerState::new(test_config()).expect("state");
        record_last_bbc(
            &state,
            &ContentType::LiveRadio,
            "bbc_radio_fourfm",
            &envelope(Some("BBC Radio 4"), Some(120.0)),
        )
        .await;
        let last = state.last_bbc.read().await.clone().expect("recorded");
        assert_eq!(last.kind, BbcContentKind::Live);
        assert_eq!(last.station_or_title, "bbc_radio_fourfm");
        assert_eq!(last.position_s, None, "live memory has no cursor");
    }

    #[tokio::test]
    async fn on_demand_play_records_title_and_zero_cursor() {
        let state = ServerState::new(test_config()).expect("state");
        record_last_bbc(
            &state,
            &ContentType::Audio,
            "the food programme",
            &envelope(Some("The Food Programme"), None),
        )
        .await;
        let last = state.last_bbc.read().await.clone().expect("recorded");
        assert_eq!(last.kind, BbcContentKind::OnDemand);
        assert_eq!(last.station_or_title, "The Food Programme");
        assert_eq!(last.position_s, Some(0.0));
    }

    #[tokio::test]
    async fn pause_refreshes_on_demand_cursor_only() {
        let state = ServerState::new(test_config()).expect("state");
        // On-demand: cursor advances to the paused position.
        record_last_bbc(
            &state,
            &ContentType::Audio,
            "more or less",
            &envelope(Some("More or Less"), Some(0.0)),
        )
        .await;
        refresh_last_bbc_position(&state, Some(312.5)).await;
        assert_eq!(
            state.last_bbc.read().await.as_ref().unwrap().position_s,
            Some(312.5)
        );

        // Live: refresh is a no-op (stays None — cold replay rejoins live).
        record_last_bbc(
            &state,
            &ContentType::LiveRadio,
            "bbc_radio_fourfm",
            &envelope(Some("BBC Radio 4"), None),
        )
        .await;
        refresh_last_bbc_position(&state, Some(99.0)).await;
        assert_eq!(
            state.last_bbc.read().await.as_ref().unwrap().position_s,
            None
        );
    }
}

#[cfg(test)]
mod resume_provider_mcp_tests {
    //! MCP-adapter tests for `dispatch_resume_provider_mcp` (provider-named
    //! resume, task 6.3): envelope shapes + the defensive pause of the
    //! outgoing provider on the duck-less MCP path. Provider-routing logic
    //! itself is covered in `playback_ops::resume::tests`.
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use radiobox_common::tool_schemas::ResumeProviderTarget;

    use crate::config::{AsrFallback, Config};
    use crate::server::{BbcContentKind, LastBbc, ServerState};
    use crate::spotify::{Provider, SpotifyClient};

    use super::dispatch_resume_provider_mcp;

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
                "radiobox-resume-mcp-test-{}.json",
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
                "radiobox-resume-mcp-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-resume-mcp-test-prefs-{}.json",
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
                "/tmp/radiobox-resume-mcp-test-no-token.json",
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
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    /// State wired to a wiremock resolver AND a non-degraded Spotify client,
    /// starting on `Provider::Spotify`.
    async fn dual_state(
        resolver_url: String,
        accounts: &MockServer,
        api: &MockServer,
        dir: &TempDir,
    ) -> Arc<ServerState> {
        let token_path = dir.path().join("spotify-token.json");
        std::fs::write(
            &token_path,
            serde_json::to_string(&json!({
                "refresh_token": "RT", "client_id": "cid", "obtained_at": 0u64,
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
        let base = ServerState::new(Config {
            resolver_url,
            ..test_config()
        })
        .expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc refs"));
        inner.spotify_client = spotify_client;
        inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
        Arc::new(inner)
    }

    #[tokio::test]
    async fn missing_target_returns_missing_target_status() {
        let state = ServerState::new(test_config()).expect("state");
        let value = dispatch_resume_provider_mcp(&state, None)
            .await
            .expect("ok envelope");
        assert_eq!(value["action"], "resume_provider");
        assert_eq!(value["status"], "missing_target");
    }

    /// MCP resume of BBC (warm) defensively pauses the active Spotify session
    /// (no listen-window duck on this path) and returns the on-demand envelope.
    #[tokio::test]
    async fn resume_bbc_defensively_pauses_spotify() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "paused"})))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/unpause"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "playing"})))
            .mount(&resolver)
            .await;
        // The defensive pause: Spotify must be paused before BBC resumes.
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/pause"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = dual_state(resolver.uri(), &accounts, &api, &dir).await;
        *state.last_bbc.write().await = Some(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "The Food Programme".to_string(),
            position_s: Some(60.0),
        });

        let value = dispatch_resume_provider_mcp(&state, Some(ResumeProviderTarget::Bbc))
            .await
            .expect("ok envelope");
        assert_eq!(value["action"], "resume_provider");
        assert_eq!(value["target"], "bbc");
        assert_eq!(value["outcome"], "bbc_on_demand");
        assert_eq!(value["title"], "The Food Programme");
        assert_eq!(*state.current_provider.read().await, Provider::Bbc);
        // Spotify pause expect(1) is verified when `api` drops.
    }

    #[tokio::test]
    async fn resume_spotify_never_played_is_nothing_playing_envelope() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        // last_spotify is None → no API calls expected at all.
        let state = dual_state("http://127.0.0.1:9".to_string(), &accounts, &api, &dir).await;
        *state.current_provider.write().await = Provider::Bbc;

        let value = dispatch_resume_provider_mcp(&state, Some(ResumeProviderTarget::Spotify))
            .await
            .expect("ok envelope");
        assert_eq!(value["action"], "resume_provider");
        assert_eq!(value["outcome"], "nothing_playing");
        assert_eq!(value["status"], "nothing_playing");
        // No switch on nothing-playing.
        assert_eq!(*state.current_provider.read().await, Provider::Bbc);
    }
}
