use std::sync::Arc;

use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_common::types::ContentType;
use serde_json::{json, Value};

use crate::resolve::{self, PlaybackEnvelope};
use crate::server::{NowPlayingState, ServerState};
use crate::spotify::{Provider, SpotifyError};

use super::errors::{map_resolve_error, AppError};

pub async fn execute_playback_control(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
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
        // refusal. Route via the same logic used by the voice path.
        action @ (PlaybackControlRequestAction::Next | PlaybackControlRequestAction::Previous) => {
            let action_name = match action {
                PlaybackControlRequestAction::Next => "next",
                PlaybackControlRequestAction::Previous => "previous",
                _ => unreachable!(),
            };
            let provider = *state.current_provider.read().await;
            return Ok(dispatch_skip_mcp(state, action, action_name, provider).await?);
        }
        // Restart is provider- and content-kind-aware: Spotify→seek 0;
        // BBC on-demand→resolver seek 0; BBC live→schedule lookup + relative
        // seek. Routes via the same logic as the voice path.
        PlaybackControlRequestAction::Restart => {
            let provider = *state.current_provider.read().await;
            return Ok(dispatch_restart_mcp(state, provider).await?);
        }
        // BackToLive — return to live edge of BBC live radio (no-op for other
        // providers/contexts). MCP path skips the parallel Piper TTS the voice
        // path uses (no TTS service in the MCP envelope).
        PlaybackControlRequestAction::BackToLive => {
            let provider = *state.current_provider.read().await;
            return Ok(dispatch_back_to_live_mcp(state, provider).await?);
        }
        // Volume: provider-aware. Spotify → read-modify-write with mutex;
        // BBC → POST /volume/host with ±10 delta.
        action @ (PlaybackControlRequestAction::VolumeUp
        | PlaybackControlRequestAction::VolumeDown) => {
            let action_name = match action {
                PlaybackControlRequestAction::VolumeUp => "volume_up",
                PlaybackControlRequestAction::VolumeDown => "volume_down",
                _ => unreachable!(),
            };
            let delta: i32 = if matches!(action, PlaybackControlRequestAction::VolumeUp) {
                10
            } else {
                -10
            };
            let provider = *state.current_provider.read().await;
            return Ok(dispatch_volume_mcp(state, action_name, delta, provider).await?);
        }
    };

    let mut current = state.last_playback.write().await;
    update_state_from_envelope(&mut current, &envelope);
    Ok(serde_json::to_value(envelope).expect("envelope should serialize"))
}

/// Provider-aware MCP dispatch for Next/Previous actions.
///
/// Mirrors the logic in `dispatch_skip` (skills/playback_control.rs) but
/// returns a plain `Value` envelope that `execute_playback_control` can
/// return directly — no `SkillOutcome` wrapper needed for the MCP path.
async fn dispatch_skip_mcp(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
    action_name: &'static str,
    provider: Provider,
) -> Result<Value, AppError> {
    match provider {
        Provider::Bbc => {
            // BBC live radio has no skip concept — graceful refusal.
            Ok(json!({
                "action": action_name,
                "status": "not_supported_for_provider",
                "provider": "bbc",
            }))
        }
        Provider::Spotify => {
            if let Some(reason) = state.spotify_client.is_degraded().await {
                return Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_unauthorised: {reason}"),
                });
            }
            let result = match action {
                PlaybackControlRequestAction::Next => state.spotify_client.next().await,
                PlaybackControlRequestAction::Previous => state.spotify_client.previous().await,
                _ => unreachable!(),
            };
            match result {
                Ok(()) => Ok(json!({
                    "action": action_name,
                    "provider": "spotify",
                })),
                Err(SpotifyError::NoActiveSession) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: "spotify_no_active_session: no active playback session".to_string(),
                }),
                Err(err) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_skip_failed: {err}"),
                }),
            }
        }
    }
}

/// Provider- and content-kind-aware MCP dispatch for Restart.
///
/// Mirrors the voice path's `dispatch_restart` (skills/playback_control.rs)
/// but returns a plain `Value` envelope. Spoken confirmations are dropped on
/// the MCP path — only the structured `result` JSON is surfaced.
async fn dispatch_restart_mcp(
    state: &Arc<ServerState>,
    provider: Provider,
) -> Result<Value, AppError> {
    match provider {
        Provider::Spotify => {
            if let Some(reason) = state.spotify_client.is_degraded().await {
                return Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_unauthorised: {reason}"),
                });
            }
            match state.spotify_client.restart_track().await {
                Ok(()) => Ok(json!({ "action": "restart", "provider": "spotify" })),
                Err(SpotifyError::NoActiveSession) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: "spotify_no_active_session: no active playback session".to_string(),
                }),
                Err(err) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_restart_failed: {err}"),
                }),
            }
        }
        Provider::Bbc => {
            // Read resolver state to decide live vs on-demand vs idle.
            let resolver_state = match crate::resolve::playback_state(&state.config).await {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(target: "playback_control", error = %err, "resolver state fetch failed during MCP restart");
                    return Ok(json!({
                        "action": "restart",
                        "status": "resolver_unavailable",
                    }));
                }
            };
            let state_str = resolver_state
                .get("state")
                .and_then(|v| v.as_str())
                .unwrap_or("idle");
            if matches!(state_str, "idle" | "stopped") {
                return Ok(json!({ "action": "restart", "status": "nothing_playing" }));
            }
            let station_id = resolver_state
                .get("stationId")
                .and_then(|v| v.as_str())
                .map(String::from);

            if station_id.is_none() {
                // BBC on-demand → absolute seek to 0.
                use crate::resolve::{seek, SeekMode, SeekOutcome};
                return match seek(&state.config, 0, SeekMode::Absolute).await {
                    Ok(SeekOutcome::Ok { .. }) => Ok(json!({
                        "action": "restart",
                        "provider": "bbc",
                        "kind": "on_demand",
                    })),
                    Ok(SeekOutcome::NoActivePlayback) | Ok(SeekOutcome::NoActiveLivePlayback) => {
                        Ok(json!({ "action": "restart", "status": "nothing_playing" }))
                    }
                    Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(json!({
                        "action": "restart",
                        "status": "seek_failed",
                        "provider": "bbc",
                        "kind": "on_demand",
                    })),
                    Err(err) => Err(AppError::PlaybackFailed {
                        tool: Some("playback_control".to_string()),
                        message: format!("resolver_seek_failed: {err}"),
                    }),
                };
            }

            // BBC live → schedule lookup + relative seek.
            let station_pid = station_id.unwrap();
            let now = chrono::Utc::now();
            let today = now.date_naive();
            let cached = {
                let cache = state.schedule_cache.read().await;
                cache.get(&station_pid, today)
            };
            let sched = match cached {
                Some(s) => s,
                None => match crate::resolve::schedule(&state.config, &station_pid, today).await {
                    Ok(s) => {
                        let mut cache = state.schedule_cache.write().await;
                        cache.insert(station_pid.clone(), today, s.clone());
                        s
                    }
                    Err(_) => {
                        return Ok(json!({
                            "action": "restart",
                            "status": "schedule_unavailable",
                            "provider": "bbc",
                            "kind": "live",
                        }));
                    }
                },
            };
            // Identify the currently airing programme. If today's schedule has
            // no match, fall back to yesterday's schedule — handles BBC programmes
            // spanning midnight UTC (e.g. started 23:30, ends 00:30).
            let current = sched
                .programmes
                .iter()
                .find(|p| p.start_time <= now && now < p.end_time);
            let programme = match current {
                Some(p) => p.clone(),
                None => {
                    let yesterday = today.pred_opt().unwrap_or(today);
                    let cached_yesterday = {
                        let cache = state.schedule_cache.read().await;
                        cache.get(&station_pid, yesterday)
                    };
                    let yesterday_sched = match cached_yesterday {
                        Some(s) => s,
                        None => {
                            match crate::resolve::schedule(&state.config, &station_pid, yesterday)
                                .await
                            {
                                Ok(s) => {
                                    let mut cache = state.schedule_cache.write().await;
                                    cache.insert(station_pid.clone(), yesterday, s.clone());
                                    s
                                }
                                Err(_) => {
                                    return Ok(json!({
                                        "action": "restart",
                                        "status": "schedule_unavailable",
                                        "provider": "bbc",
                                        "kind": "live",
                                    }));
                                }
                            }
                        }
                    };
                    match yesterday_sched
                        .programmes
                        .iter()
                        .find(|p| p.start_time <= now && now < p.end_time)
                    {
                        Some(p) => p.clone(),
                        None => {
                            return Ok(json!({
                                "action": "restart",
                                "status": "schedule_unavailable",
                                "provider": "bbc",
                                "kind": "live",
                            }));
                        }
                    }
                }
            };
            let delta_s = (now - programme.start_time).num_seconds().max(0) as u32;
            let programme_title = programme.title.clone();
            use crate::resolve::{seek, SeekMode, SeekOutcome};
            match seek(&state.config, delta_s, SeekMode::RelativeBackFromLive).await {
                Ok(SeekOutcome::Ok { rewound_s, .. }) => Ok(json!({
                    "action": "restart",
                    "provider": "bbc",
                    "kind": "live",
                    "rewound_s": rewound_s.unwrap_or(delta_s),
                    "programme_title": programme_title,
                })),
                Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(json!({
                    "action": "restart",
                    "status": "rewind_out_of_buffer",
                    "provider": "bbc",
                    "kind": "live",
                })),
                Ok(SeekOutcome::NoActivePlayback) | Ok(SeekOutcome::NoActiveLivePlayback) => {
                    Ok(json!({ "action": "restart", "status": "nothing_playing" }))
                }
                Err(err) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("resolver_seek_failed: {err}"),
                }),
            }
        }
    }
}

/// MCP dispatch for BackToLive. Mirrors the voice path (`back_to_live.rs`)
/// minus the parallel Piper TTS — MCP returns the structured envelope only.
async fn dispatch_back_to_live_mcp(
    state: &Arc<ServerState>,
    provider: Provider,
) -> Result<Value, AppError> {
    if matches!(provider, Provider::Spotify) {
        return Ok(json!({
            "action": "back_to_live",
            "status": "not_applicable",
            "provider": "spotify",
        }));
    }
    let resolver_state = match crate::resolve::playback_state(&state.config).await {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver state fetch failed during MCP back_to_live");
            return Ok(json!({ "action": "back_to_live", "status": "resolver_unavailable" }));
        }
    };
    let state_str = resolver_state
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("idle");
    if matches!(state_str, "idle" | "stopped") {
        return Ok(json!({ "action": "back_to_live", "status": "nothing_playing" }));
    }
    if resolver_state
        .get("stationId")
        .and_then(|v| v.as_str())
        .is_none()
    {
        return Ok(json!({
            "action": "back_to_live",
            "status": "not_applicable",
            "provider": "bbc",
            "kind": "on_demand",
        }));
    }
    use crate::resolve::{seek, SeekMode, SeekOutcome};
    match seek(&state.config, 0, SeekMode::LiveEdge).await {
        Ok(SeekOutcome::Ok { swapped, .. }) => Ok(json!({
            "action": "back_to_live",
            "provider": "bbc",
            "kind": "live",
            "swapped": swapped.unwrap_or(false),
        })),
        Ok(SeekOutcome::NoActiveLivePlayback) | Ok(SeekOutcome::NoActivePlayback) => Ok(json!({
            "action": "back_to_live",
            "status": "nothing_playing",
        })),
        Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(json!({
            "action": "back_to_live",
            "status": "seek_failed",
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: format!("resolver_seek_failed: {err}"),
        }),
    }
}

/// MCP dispatch for VolumeUp/VolumeDown. Per §D9 both providers route to
/// the host ALSA mixer via resolver `/volume/host`; envelope reports the
/// caller's `current_provider` for visibility but the underlying call is
/// the same.
async fn dispatch_volume_mcp(
    state: &Arc<ServerState>,
    action_name: &'static str,
    delta: i32,
    provider: Provider,
) -> Result<Value, AppError> {
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };
    match crate::resolve::host_volume(&state.config, delta).await {
        Ok(result) => Ok(json!({
            "action": action_name,
            "provider": provider_name,
            "volume_percent": result.volume_percent,
            "clamped": result.clamped,
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: format!("resolver_volume_failed: {err}"),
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

fn update_state_from_envelope(current: &mut NowPlayingState, envelope: &PlaybackEnvelope) {
    current.state = envelope.state.clone();
    current.media_time = envelope.position_s;
    current.duration = envelope.duration_s;
    current.source = envelope.source.clone().or_else(|| current.source.clone());
    current.title = envelope.title.clone().or_else(|| current.title.clone());
    current.tier = envelope.tier.clone();
}
