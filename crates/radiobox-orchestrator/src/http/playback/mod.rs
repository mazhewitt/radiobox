use std::sync::Arc;

use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_common::types::ContentType;
use serde_json::{json, Value};

use crate::playback_ops::{
    back_to_live_precheck, back_to_live_seek, restart as playback_restart, skip as playback_skip,
    spotify_pause_resume, volume as playback_volume, volume_set as playback_volume_set,
    BackToLivePrecheck, BackToLiveSeekOutcome, PlaybackOpsError, RestartOutcome, SkipDirection,
    SkipOutcome, SpotifyPauseResume, SpotifyPauseResumeFailure, VolumeOutcome,
};
use crate::resolve::{self, PlaybackEnvelope};
use crate::server::{BbcContentKind, LastBbc, NowPlayingState, ServerState};
use crate::spotify::{Provider, SpotifyError};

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
    // Pause/Stop/Resume while Spotify is current go to the Spotify Web API
    // via the core shared with the voice skill. Never writes current_provider.
    if matches!(
        action,
        PlaybackControlRequestAction::Pause
            | PlaybackControlRequestAction::Stop
            | PlaybackControlRequestAction::Resume
    ) && state.playback.current_provider().await == Provider::Spotify
    {
        return dispatch_spotify_pause_resume_mcp(state, action).await;
    }

    let envelope = match action {
        PlaybackControlRequestAction::Pause => resolve::pause(state.config.as_ref())
            .await
            .map_err(|err| map_resolve_error("playback_control", err))?,
        PlaybackControlRequestAction::Stop => resolve::stop(state.config.as_ref())
            .await
            .map_err(|err| map_resolve_error("playback_control", err))?,
        PlaybackControlRequestAction::Resume => resume_bbc_bare(state).await?,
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

    state
        .playback
        .update_now_playing(|current| update_state_from_envelope(current, &envelope))
        .await;
    Ok(serde_json::to_value(envelope).expect("envelope should serialize"))
}

/// Thin MCP adapter for Pause/Stop/Resume while `current_provider ==
/// Spotify`. Stop maps to pause (Spotify has no separate stop). No TTS and no
/// degraded force-stop fallback on this path: the MCP envelope has no
/// confirmation slot.
async fn dispatch_spotify_pause_resume_mcp(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
) -> Result<Value, AppError> {
    let (op, action_name) = match action {
        PlaybackControlRequestAction::Pause => (SpotifyPauseResume::Pause, "pause"),
        PlaybackControlRequestAction::Stop => (SpotifyPauseResume::Pause, "stop"),
        PlaybackControlRequestAction::Resume => (SpotifyPauseResume::Resume, "resume"),
        _ => unreachable!("dispatch_spotify_pause_resume_mcp called with {action:?}"),
    };
    let err = match spotify_pause_resume(state, op).await {
        Ok(()) => {
            return Ok(json!({
                "action": action_name,
                "provider": "spotify",
            }))
        }
        Err(SpotifyPauseResumeFailure::Degraded(reason)) => {
            PlaybackOpsError::SpotifyUnauthorised(reason)
        }
        Err(SpotifyPauseResumeFailure::Call(SpotifyError::Degraded { reason })) => {
            PlaybackOpsError::SpotifyUnauthorised(reason)
        }
        Err(SpotifyPauseResumeFailure::Call(SpotifyError::DeviceNotFound { name })) => {
            PlaybackOpsError::SpotifyDeviceNotFound(name)
        }
        Err(SpotifyPauseResumeFailure::Call(SpotifyError::NoActiveSession)) => {
            PlaybackOpsError::SpotifyNoActiveSession
        }
        Err(SpotifyPauseResumeFailure::Call(other)) => {
            // No PlaybackOpsError variant fits a generic player-call failure;
            // keep the same `<kind>: <detail>` message shape.
            return Err(AppError::PlaybackFailed {
                tool: Some("playback_control".to_string()),
                message: format!("spotify_playback_failed: {other}"),
            });
        }
    };
    Err(AppError::PlaybackFailed {
        tool: Some("playback_control".to_string()),
        message: err.to_string(),
    })
}

/// Bare `resume` on the BBC: reuse the provider-named-resume BBC routing
/// (`playback_ops::resume::resume_bbc` — warm unpause / exact-episode cold
/// replay / live-edge rejoin) WITHOUT writing `current_provider` or pausing
/// Spotify. The returned envelope is the resolver state after resuming,
/// so the response shape is unchanged.
async fn resume_bbc_bare(state: &Arc<ServerState>) -> Result<PlaybackEnvelope, AppError> {
    let Some(last) = state.playback.last_bbc().await else {
        return Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: "no previous playback to resume".to_string(),
        });
    };
    let value = crate::playback_ops::resume::resume_bbc_bare(state, last)
        .await
        .map_err(|err| AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: err.to_string(),
        })?;
    serde_json::from_value(value).map_err(|err| AppError::PlaybackFailed {
        tool: Some("playback_control".to_string()),
        message: format!("unexpected resolver state: {err}"),
    })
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
            ..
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
        Ok(BackToLiveSeekOutcome::SeekFailed) => {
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
    let provider = state.playback.current_provider().await;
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
    let provider = state.playback.current_provider().await;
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

/// A BBC play dispatch succeeded: record the now-playing envelope and the
/// per-provider BBC memory in one step (`PlaybackMemory::record_bbc_play`).
/// The single entry point for every BBC play success path (live/scoped BBC
/// dispatch, ranked on-demand, bare episode stepping).
pub async fn record_bbc_play(
    state: &Arc<ServerState>,
    tool: &str,
    content_type: &ContentType,
    name: &str,
    envelope: &PlaybackEnvelope,
) {
    state
        .playback
        .record_bbc_play(
            tool,
            envelope,
            last_bbc_from_play(content_type, name, envelope),
        )
        .await;
}

/// Record per-provider BBC memory on a successful play. The sole basis for
/// the provider-named-resume "nothing playing on the BBC" decision and the
/// cold-replay target. Live plays store no episode identity (a cold replay
/// rejoins the live edge); on-demand stores the programme id and episode pid
/// so a cold replay restores the exact episode. No position is stored here —
/// the resolver's per-episode memory owns that. See `provider-named-resume`
/// design D1 and `bbc-episode-navigation` decision 1.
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
    state
        .playback
        .remember_bbc(last_bbc_from_play(content_type, name, envelope))
        .await;
}

fn last_bbc_from_play(
    content_type: &ContentType,
    name: &str,
    envelope: &PlaybackEnvelope,
) -> LastBbc {
    let (kind, station_or_title, programme_id, episode_pid, programme_title) = match content_type {
        ContentType::LiveRadio => (BbcContentKind::Live, name.to_string(), None, None, None),
        _ => {
            // Episode identity is only replayable by pid on the Tier 1 (RSS)
            // path: a cold "resume the BBC" posts `/play/chosen { episode_pid }`
            // with `source: tier1`, and a Tier 3 brand has no feed item to
            // select. A Tier 3 item that happened to record a pid therefore
            // keeps the title-only memory and re-resolves by title as before.
            let tier1 = envelope.source.as_deref() == Some("tier1");
            (
                BbcContentKind::OnDemand,
                envelope.title.clone().unwrap_or_else(|| name.to_string()),
                envelope.programme_id.clone().filter(|_| tier1),
                envelope.episode_pid.clone().filter(|_| tier1),
                // The label the caller played this item under — the PROGRAMME.
                // Kept apart from `station_or_title` above, which is the
                // envelope title and therefore timing-dependent: the resolver
                // seeds the playing state with the ContentRef title (on Tier 1
                // the composed "<programme> — <episode>") and mpv's
                // `media-title` event then overwrites it with the bare episode
                // title, so the reply carries whichever won the race. Neither
                // shape is the programme, so the two cannot be conflated.
                Some(name.to_string()),
            )
        }
    };
    LastBbc {
        kind,
        station_or_title,
        programme_id,
        episode_pid,
        programme_title,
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
mod back_to_live_mcp_tests;
#[cfg(test)]
mod last_bbc_memory_tests;
#[cfg(test)]
mod pause_stop_resume_spotify_mcp_tests;
#[cfg(test)]
mod playback_ops_error_to_app_error_mapping;
#[cfg(test)]
mod restart_mcp_tests;
#[cfg(test)]
mod resume_mcp_tests;
#[cfg(test)]
mod resume_provider_mcp_tests;
#[cfg(test)]
mod resume_provider_mcp_pause_order_tests;
#[cfg(test)]
mod seek_mcp_no_resume_tests;
#[cfg(test)]
mod skip_mcp_tests;
#[cfg(test)]
mod tests_common;
#[cfg(test)]
mod volume_mcp_tests;
#[cfg(test)]
mod volume_set_mcp_tests;
