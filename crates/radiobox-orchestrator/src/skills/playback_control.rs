//! PlaybackControlSkill — bare playback verbs (pause, stop, resume, next,
//! louder/quieter). Owns its dispatch directly: applies the chime override
//! when active, then calls `http::execute_playback_control` (which is
//! shared with the post_tool path) and wraps the result.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillOutcome, Utterance,
};
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use radiobox_common::skill_prompts::{playback_control_tools, PLAYBACK_CONTROL_PROMPT_FRAGMENT};
use regex::Regex;
use serde_json::{json, Value};

use super::shared::{chime_override_for_stop, normalise_utterance};
use super::OrchestratorContext;
use crate::confirmation::{dispatch_confirmation, speak_error};
use crate::http::{app_error_to_skill_failure, execute_playback_control};
use crate::spotify::{Provider, SpotifyError};

struct PlaybackPattern {
    regex: Regex,
    action: PlaybackAction,
}

static PLAYBACK_PATTERNS: LazyLock<Vec<PlaybackPattern>> = LazyLock::new(|| {
    let mk = |re: &str, action: PlaybackAction| PlaybackPattern {
        regex: Regex::new(re).unwrap(),
        action,
    };
    vec![
        // `bye` is a common ASR mishearing of "stop" after the wake
        // phrase strips ("hey jarvis, stop" → ASR sometimes hears
        // "bye!" → normalise → "bye"). Map it to stop so the user's
        // intent lands even when ASR is shaky on that token.
        mk(r"^(?:stop|bye)$", PlaybackAction::Stop),
        mk(r"^pause$", PlaybackAction::Pause),
        mk(r"^resume$", PlaybackAction::Resume),
        mk(r"^(?:next|skip)$", PlaybackAction::Next),
        mk(
            r"^(?:louder|turn (?:it|that) up|volume up)$",
            PlaybackAction::VolumeUp,
        ),
        mk(
            r"^(?:quieter|turn (?:it|that) down|volume down)$",
            PlaybackAction::VolumeDown,
        ),
        mk(
            r"^(?:previous|previous track|go back)$",
            PlaybackAction::Previous,
        ),
        mk(
            r"^(?:restart(?: (?:the )?(?:track|episode|programme))?|rewind to the (?:beginning|start)|start over|play (?:it )?again)$",
            PlaybackAction::Restart,
        ),
    ]
});

pub struct PlaybackControlSkill;

impl PlaybackControlSkill {
    pub fn new() -> Self {
        Self
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        for entry in PLAYBACK_PATTERNS.iter() {
            if entry.regex.is_match(&normalised) {
                return Some(ResolvedCommand {
                    playable: ResolvedPlayable::Playback(entry.action),
                    heard_text: utt.text.trim().to_string(),
                });
            }
        }
        None
    }
}

impl Default for PlaybackControlSkill {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for PlaybackControlSkill {
    fn id(&self) -> &'static str {
        "playback-control"
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        Some(dispatch_playback(ctx, &resolved, IntentVia::Regex).await)
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(PLAYBACK_CONTROL_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        playback_control_tools()
    }
}

/// Dispatch a pre-resolved playback command. Exposed so `BbcSkill` can
/// call it when the LLM returns `playback_control` from open-vocab audio.
pub(crate) async fn dispatch_playback(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(outcome) = chime_override_for_stop(ctx, resolved).await {
        return Ok(outcome);
    }

    let action = match &resolved.playable {
        ResolvedPlayable::Playback(a) => *a,
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_playback received non-playback playable: {other:?}"),
            ))
        }
    };
    let action_name = playback_action_name(action);

    // Provider-aware branch (per add-spotify-playback design D6).
    // When Spotify took ownership of playback (`current_provider ==
    // Spotify` set by a successful play_spotify dispatch), pause/stop/
    // resume must hit the Spotify Web API instead of mpv. The provider
    // flag is set only by content-provider success paths — pause does
    // NOT change it, so a subsequent pause still routes correctly.
    let provider = *ctx.state.current_provider.read().await;
    tracing::info!(
        target: "spotify",
        action = action_name,
        provider = ?provider,
        "playback_control provider branch",
    );

    // Next and Previous are provider-specific: Spotify supports them
    // (Web API skip), BBC live radio does not (graceful refusal with
    // spoken "there's nothing to skip on the radio"). Handle them here
    // before falling through to the request_action mapping used by
    // Pause/Resume/Stop.
    if matches!(action, PlaybackAction::Next | PlaybackAction::Previous) {
        return dispatch_skip(ctx, resolved, via, action, action_name, provider).await;
    }
    if matches!(action, PlaybackAction::Restart) {
        return dispatch_restart(ctx, resolved, via, provider).await;
    }
    if matches!(action, PlaybackAction::VolumeUp | PlaybackAction::VolumeDown) {
        return dispatch_volume(ctx, resolved, via, action, provider).await;
    }

    let (request_action, confirmation_text) = match action {
        PlaybackAction::Pause => (PlaybackControlRequestAction::Pause, "Paused"),
        PlaybackAction::Resume => (PlaybackControlRequestAction::Resume, "Resumed playback"),
        PlaybackAction::Stop => (PlaybackControlRequestAction::Stop, "Stopped"),
        // All other variants are handled above — this arm is exhaustive for the
        // compiler but should never be reached at runtime.
        PlaybackAction::Next
        | PlaybackAction::Previous
        | PlaybackAction::Restart
        | PlaybackAction::VolumeUp
        | PlaybackAction::VolumeDown => unreachable!(),
    };

    if provider == Provider::Spotify {
        return dispatch_spotify_playback(ctx, resolved, via, request_action, action_name).await;
    }

    // Concurrent confirmation + playback (preserves the legacy
    // execute_voice_post_action latency win).
    let (playback_result, tts) = tokio::join!(
        execute_playback_control(&ctx.state, request_action),
        dispatch_confirmation(&ctx.state, confirmation_text),
    );
    let playback = match playback_result {
        Ok(p) => p,
        Err(err) => {
            let mut failure = app_error_to_skill_failure(err);
            // Stop is a "user wants to be done" command — speaking an error
            // ("Sorry, I could not control playback") would be jarring.
            // Pause/resume failures still announce themselves.
            if matches!(request_action, PlaybackControlRequestAction::Stop) {
                failure.speak_error_on_failure = false;
            }
            if let Some(diag) = tts {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure.confirmation_tts = Some(value);
                }
            }
            return Err(failure);
        }
    };

    let mut result = json!({
        "heard_text": resolved.heard_text,
        "action": action_name,
        "playback": playback,
    });
    if let Some(tts) = tts {
        let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
        result["tts"] = diag;
    }

    // Playback intent transitions: Stop/Pause → UserStopped (no auto
    // resume on the next listen), Resume → Playing (clears UserStopped).
    // Skip / volume don't change the playing/stopped state.
    match request_action {
        PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop => {
            crate::playback_intent::enter_user_stopped(&ctx.state).await;
        }
        PlaybackControlRequestAction::Resume => {
            crate::playback_intent::enter_playing(&ctx.state, Provider::Bbc).await;
        }
        _ => {}
    }

    Ok(SkillOutcome {
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
    })
}

/// Provider-aware dispatch for Next and Previous actions.
///
/// - Spotify: calls `SpotifyClient::next()` / `previous()`. Success is
///   silent (the new track IS the confirmation, per design D3). On
///   `SpotifyError::NoActiveSession`, returns a spoken refusal.
/// - BBC: live radio has no track concept. Returns a graceful ok:true
///   envelope with a spoken "there's nothing to skip on the radio".
async fn dispatch_skip(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    action: PlaybackAction,
    action_name: &'static str,
    provider: Provider,
) -> Result<SkillOutcome, SkillFailure> {
    match provider {
        Provider::Bbc => {
            // BBC live radio has no skip concept — return a graceful
            // refusal with a spoken explanation.
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": action_name,
                    "status": "not_supported_for_provider",
                    "provider": "bbc",
                }),
                confirmation: Some(radiobox_voice::skill::Confirmation::text(
                    "there's nothing to skip on the radio",
                )),
                activation_args: super::shared::activation_args_for(resolved),
                // We refused the skip but /listening/start paused the radio
                // for the mic. Resume so the user doesn't hear silence.
                attributed_skill: Some("playback-control"),
            })
        }
        Provider::Spotify => {
            if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
                let mut failure = SkillFailure::new(
                    SkillFailureKind::Internal,
                    format!("spotify_unauthorised: {reason}"),
                )
                .with_tool("playback_control");
                if let Some(diag) =
                    speak_error(&ctx.state, "Sorry, Spotify isn't authorised right now.").await
                {
                    if let Ok(value) = serde_json::to_value(&diag) {
                        failure = failure.with_existing_error_tts(value);
                    }
                }
                return Err(failure.silent());
            }

            let api_result = match action {
                PlaybackAction::Next => ctx.state.spotify_client.next().await,
                PlaybackAction::Previous => ctx.state.spotify_client.previous().await,
                _ => unreachable!(),
            };

            match api_result {
                Ok(()) => {
                    // Skip implicitly resumes — the new track plays. Clear
                    // any UserStopped from a prior stop and mark Playing.
                    crate::playback_intent::enter_playing(&ctx.state, Provider::Spotify).await;
                    Ok(SkillOutcome {
                        via,
                        tool: Some("playback_control".to_string()),
                        result: json!({
                            "action": action_name,
                            "provider": "spotify",
                        }),
                        // Silent — the new track starting IS the confirmation
                        // (per add-spotify-playback design.md D3).
                        confirmation: None,
                        activation_args: super::shared::activation_args_for(resolved),
                        // /listening/start paused Spotify for the mic;
                        // Spotify's `next` does not auto-resume on a paused
                        // device. The state transition above makes
                        // end_listen route the resume correctly.
                        attributed_skill: Some("playback-control"),
                    })
                },
                Err(SpotifyError::NoActiveSession) => {
                    let spoken = "nothing's playing on Spotify";
                    let mut failure = SkillFailure::new(
                        SkillFailureKind::ResolveFailed,
                        format!("spotify_no_active_session: no active playback session"),
                    )
                    .with_tool("playback_control");
                    if let Some(diag) = speak_error(&ctx.state, spoken).await {
                        if let Ok(value) = serde_json::to_value(&diag) {
                            failure = failure.with_existing_error_tts(value);
                        }
                    }
                    Err(failure.silent())
                }
                Err(err) => {
                    tracing::warn!(
                        target: "spotify",
                        action = action_name,
                        error = %err,
                        "spotify skip failed",
                    );
                    let spoken = "Sorry, Spotify isn't reachable right now.";
                    let (kind, diagnostic) = match &err {
                        SpotifyError::Degraded { .. } => (
                            SkillFailureKind::Internal,
                            "spotify_unauthorised",
                        ),
                        SpotifyError::DeviceNotFound { .. } => (
                            SkillFailureKind::ResolveFailed,
                            "spotify_device_not_found",
                        ),
                        _ => (SkillFailureKind::Internal, "spotify_skip_failed"),
                    };
                    let mut failure =
                        SkillFailure::new(kind, format!("{diagnostic}: {err}"))
                            .with_tool("playback_control");
                    if let Some(diag) = speak_error(&ctx.state, spoken).await {
                        if let Ok(value) = serde_json::to_value(&diag) {
                            failure = failure.with_existing_error_tts(value);
                        }
                    }
                    Err(failure.silent())
                }
            }
        }
    }
}

/// Provider- and content-kind-aware dispatch for `Restart`.
///
/// - **Spotify**: `SpotifyClient::restart_track()` (seek to position 0 of the
///   currently playing track). Silent on success. `NoActiveSession` → spoken
///   "nothing's playing on Spotify".
/// - **BBC idle/stopped**: spoken refusal "nothing's playing to restart".
/// - **BBC on-demand** (episode/podcast, identified by absent `stationId` on
///   resolver state): resolver `POST /seek` with `position_s: 0`. Silent on
///   success.
/// - **BBC live** (resolver state carries `stationId`): look up the BBC
///   schedule for the active station, identify the currently airing programme,
///   compute `delta_s` since `programme.start_time`, and `POST /seek` with
///   `position_s: delta_s, mode: "relative_back_from_live"`. Spoken
///   confirmation includes the programme title. `seek_out_of_buffer` and
///   schedule-fetch failures both surface as spoken refusals.
async fn dispatch_restart(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    provider: Provider,
) -> Result<SkillOutcome, SkillFailure> {
    if provider == Provider::Spotify {
        return dispatch_restart_spotify(ctx, resolved, via).await;
    }
    dispatch_restart_bbc(ctx, resolved, via).await
}

async fn dispatch_restart_spotify(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
        let mut failure = SkillFailure::new(
            SkillFailureKind::Internal,
            format!("spotify_unauthorised: {reason}"),
        )
        .with_tool("playback_control");
        if let Some(diag) =
            speak_error(&ctx.state, "Sorry, Spotify isn't authorised right now.").await
        {
            if let Ok(value) = serde_json::to_value(&diag) {
                failure = failure.with_existing_error_tts(value);
            }
        }
        return Err(failure.silent());
    }

    match ctx.state.spotify_client.restart_track().await {
        Ok(()) => {
            crate::playback_intent::enter_playing(&ctx.state, Provider::Spotify).await;
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({ "action": "restart", "provider": "spotify" }),
                // Silent — the track restarting from 0 IS the confirmation
                // (per design D3 in the playback-control-skip-volume change).
                confirmation: None,
                activation_args: super::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
            })
        },
        Err(SpotifyError::NoActiveSession) => {
            let mut failure = SkillFailure::new(
                SkillFailureKind::ResolveFailed,
                "spotify_no_active_session: no active playback session".to_string(),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "nothing's playing on Spotify").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
        Err(err) => {
            tracing::warn!(
                target: "spotify",
                error = %err,
                "spotify restart failed",
            );
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("spotify_restart_failed: {err}"),
            )
            .with_tool("playback_control");
            if let Some(diag) =
                speak_error(&ctx.state, "Sorry, Spotify isn't reachable right now.").await
            {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
    }
}

/// Refusal helper: returns an `ok: true` envelope with a spoken phrase. Used
/// for the various "we heard you but can't do it" outcomes (idle, live rewind
/// out of buffer, schedule lookup failed).
fn restart_refusal_envelope(
    resolved: &ResolvedCommand,
    via: IntentVia,
    result: Value,
    spoken: &str,
) -> SkillOutcome {
    SkillOutcome {
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: Some(radiobox_voice::skill::Confirmation::text(spoken)),
        activation_args: super::shared::activation_args_for(resolved),
        // Refusal envelope — /listening/start paused playback for the mic,
        // but we declined to act. Resume so the user doesn't sit in silence
        // after a "we heard you but can't" response.
        attributed_skill: Some("playback-control"),
    }
}

async fn dispatch_restart_bbc(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    // 1. Read resolver state to decide live vs on-demand vs idle.
    let state = match crate::resolve::playback_state(&ctx.state.config).await {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver state fetch failed during restart");
            return Ok(restart_refusal_envelope(
                resolved,
                via,
                json!({ "action": "restart", "status": "resolver_unavailable" }),
                "Sorry, I can't reach the player right now.",
            ));
        }
    };
    let resolver_state = state.get("state").and_then(|v| v.as_str()).unwrap_or("idle");
    if matches!(resolver_state, "idle" | "stopped") {
        return Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({ "action": "restart", "status": "nothing_playing" }),
            "nothing's playing to restart",
        ));
    }

    // 2. Station ID presence is the live/on-demand discriminator. Only the
    //    live-radio resolver path sets `stationId` on PlaybackState; on-demand
    //    content leaves it absent.
    let station_id = state.get("stationId").and_then(|v| v.as_str()).map(String::from);

    if station_id.is_none() {
        // On-demand: seek to absolute 0.
        return dispatch_restart_bbc_on_demand(ctx, resolved, via).await;
    }
    dispatch_restart_bbc_live(ctx, resolved, via, station_id.unwrap()).await
}

async fn dispatch_restart_bbc_on_demand(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    use crate::resolve::{seek, SeekMode, SeekOutcome};
    match seek(&ctx.state.config, 0, SeekMode::Absolute).await {
        Ok(SeekOutcome::Ok { .. }) => {
            crate::playback_intent::enter_playing(&ctx.state, Provider::Bbc).await;
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": "restart",
                    "provider": "bbc",
                    "kind": "on_demand",
                }),
                confirmation: None,
                activation_args: super::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
            })
        },
        Ok(SeekOutcome::NoActivePlayback) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({ "action": "restart", "status": "nothing_playing" }),
            "nothing's playing to restart",
        )),
        Ok(SeekOutcome::OutOfBuffer { .. }) => {
            // Out-of-buffer doesn't apply to absolute on-demand seeks but the
            // resolver returns it for malformed paths; surface as a generic
            // refusal.
            Ok(restart_refusal_envelope(
                resolved,
                via,
                json!({ "action": "restart", "status": "seek_failed", "provider": "bbc", "kind": "on_demand" }),
                "Sorry, I couldn't restart that.",
            ))
        }
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver seek failed during restart");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_seek_failed: {err}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "Sorry, I couldn't restart that.").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
    }
}

async fn dispatch_restart_bbc_live(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    station_id: String,
) -> Result<SkillOutcome, SkillFailure> {
    use crate::resolve::{schedule, seek, SeekMode, SeekOutcome};

    // Look up today's schedule (cache-first).
    let now = chrono::Utc::now();
    let today = now.date_naive();
    let cached = {
        let cache = ctx.state.schedule_cache.read().await;
        cache.get(&station_id, today)
    };
    let sched = match cached {
        Some(s) => s,
        None => match schedule(&ctx.state.config, &station_id, today).await {
            Ok(s) => {
                let mut cache = ctx.state.schedule_cache.write().await;
                cache.insert(station_id.clone(), today, s.clone());
                s
            }
            Err(err) => {
                tracing::warn!(target: "playback_control", station_id = %station_id, error = %err, "schedule fetch failed");
                return Ok(restart_refusal_envelope(
                    resolved,
                    via,
                    json!({
                        "action": "restart",
                        "status": "schedule_unavailable",
                        "provider": "bbc",
                        "kind": "live",
                    }),
                    "couldn't find the start of this programme",
                ));
            }
        },
    };

    // Identify the currently airing programme (start_time <= now < end_time).
    // If today's schedule has no matching programme, fall back to yesterday's
    // schedule — this handles BBC programmes that span midnight UTC (e.g. a
    // show that started at 23:30 UTC the previous day and ends at 00:30 UTC today).
    let current = sched
        .programmes
        .iter()
        .find(|p| p.start_time <= now && now < p.end_time);
    let programme = match current {
        Some(p) => p.clone(),
        None => {
            // Try yesterday's schedule before giving up.
            let yesterday = today.pred_opt().unwrap_or(today);
            let cached_yesterday = {
                let cache = ctx.state.schedule_cache.read().await;
                cache.get(&station_id, yesterday)
            };
            let yesterday_sched = match cached_yesterday {
                Some(s) => s,
                None => match schedule(&ctx.state.config, &station_id, yesterday).await {
                    Ok(s) => {
                        let mut cache = ctx.state.schedule_cache.write().await;
                        cache.insert(station_id.clone(), yesterday, s.clone());
                        s
                    }
                    Err(_) => {
                        // Yesterday's schedule also unavailable — give up.
                        return Ok(restart_refusal_envelope(
                            resolved,
                            via,
                            json!({
                                "action": "restart",
                                "status": "schedule_unavailable",
                                "provider": "bbc",
                                "kind": "live",
                            }),
                            "couldn't find the start of this programme",
                        ));
                    }
                },
            };
            match yesterday_sched
                .programmes
                .iter()
                .find(|p| p.start_time <= now && now < p.end_time)
            {
                Some(p) => p.clone(),
                None => {
                    return Ok(restart_refusal_envelope(
                        resolved,
                        via,
                        json!({
                            "action": "restart",
                            "status": "schedule_unavailable",
                            "provider": "bbc",
                            "kind": "live",
                        }),
                        "couldn't find the start of this programme",
                    ));
                }
            }
        }
    };
    let delta_s = (now - programme.start_time).num_seconds().max(0) as u32;
    let programme_title = programme.title.clone();

    match seek(&ctx.state.config, delta_s, SeekMode::RelativeBackFromLive).await {
        Ok(SeekOutcome::Ok { rewound_s, .. }) => {
            crate::playback_intent::enter_playing(&ctx.state, Provider::Bbc).await;
            let spoken = format!("going back to the start of {programme_title}");
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": "restart",
                    "provider": "bbc",
                    "kind": "live",
                    "rewound_s": rewound_s.unwrap_or(delta_s),
                    "programme_title": programme_title,
                }),
                confirmation: Some(radiobox_voice::skill::Confirmation::text(spoken)),
                activation_args: super::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
            })
        }
        Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({
                "action": "restart",
                "status": "rewind_out_of_buffer",
                "provider": "bbc",
                "kind": "live",
            }),
            "can't rewind that far on live radio",
        )),
        Ok(SeekOutcome::NoActivePlayback) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({ "action": "restart", "status": "nothing_playing" }),
            "nothing's playing to restart",
        )),
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver seek failed during live restart");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_seek_failed: {err}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "Sorry, I couldn't restart that.").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
    }
}

/// Volume dispatch for both providers via the host ALSA mixer.
///
/// POSTs `{ delta_percent: ±10 }` to resolver `/volume/host`. The envelope
/// reports `provider` from `current_provider` so callers can still see which
/// content was playing when the command fired, but the underlying mixer call
/// is identical for Spotify and BBC. Silent — the audible level change is the
/// confirmation. See [design.md §D9](../../../../openspec/changes/playback-control-skip-volume/design.md).
async fn dispatch_volume(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    action: PlaybackAction,
    provider: Provider,
) -> Result<SkillOutcome, SkillFailure> {
    let action_name = playback_action_name(action);
    let delta: i32 = if action == PlaybackAction::VolumeUp { 10 } else { -10 };
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };

    match crate::resolve::host_volume(&ctx.state.config, delta).await {
        Ok(result) => Ok(SkillOutcome {
            via,
            tool: Some("playback_control".to_string()),
            result: json!({
                "action": action_name,
                "provider": provider_name,
                "volume_percent": result.volume_percent,
                "clamped": result.clamped,
            }),
            confirmation: None,
            activation_args: super::shared::activation_args_for(resolved),
            attributed_skill: Some("playback-control"),
        }),
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, action = action_name, "host_volume failed");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_volume_failed: {err}"),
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
    }
}

/// Spotify branch of dispatch_playback. Maps pause/stop to Spotify's
/// pause, resume to resume. Errors map to spoken phrases per
/// `add-spotify-playback/design.md` D7.
async fn dispatch_spotify_playback(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    request_action: PlaybackControlRequestAction,
    action_name: &'static str,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
        let mut failure = SkillFailure::new(SkillFailureKind::Internal, format!("spotify_unauthorised: {reason}"))
            .with_tool("playback_control");
        if let Some(diag) = speak_error(&ctx.state, "Sorry, Spotify isn't authorised right now.").await {
            if let Ok(value) = serde_json::to_value(&diag) {
                failure = failure.with_existing_error_tts(value);
            }
        }
        return Err(failure.silent());
    }

    // dispatch_spotify_playback is only reached for Pause/Stop/Resume;
    // Next/Previous are handled upstream by dispatch_skip.
    let result = match request_action {
        PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop => {
            ctx.state.spotify_client.pause().await
        }
        PlaybackControlRequestAction::Resume => ctx.state.spotify_client.resume().await,
        other => {
            // This arm is unreachable at runtime: dispatch_playback routes
            // Next/Previous via dispatch_skip, Restart via dispatch_restart, and
            // VolumeUp/VolumeDown via dispatch_volume — all before reaching here.
            // Only Pause/Stop/Resume arrive at dispatch_spotify_playback. The arm
            // exists only because PlaybackControlRequestAction has more variants
            // than the compiler can verify are excluded by the caller.
            tracing::warn!(
                target: "spotify",
                action = ?other,
                "dispatch_spotify_playback reached unexpectedly for non-pause/resume action",
            );
            unreachable!(
                "dispatch_spotify_playback called with {other:?}; caller must pre-filter non-pause/resume actions"
            )
        }
    };

    match result {
        Ok(()) => {
            match request_action {
                PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop => {
                    crate::playback_intent::enter_user_stopped(&ctx.state).await;
                }
                PlaybackControlRequestAction::Resume => {
                    crate::playback_intent::enter_playing(&ctx.state, Provider::Spotify).await;
                }
                _ => {}
            }
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "heard_text": resolved.heard_text,
                    "action": action_name,
                    "source": "spotify",
                    "state": match request_action {
                        PlaybackControlRequestAction::Resume => "playing",
                        _ => "paused",
                    },
                }),
                confirmation: None,
                activation_args: super::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
            })
        },
        Err(err) => {
            tracing::warn!(
                target: "spotify",
                action = action_name,
                error = %err,
                "spotify playback_control failed",
            );
            let (spoken, kind, diagnostic): (&str, SkillFailureKind, &str) = match &err {
                SpotifyError::Degraded { .. } => (
                    "Sorry, Spotify isn't authorised right now.",
                    SkillFailureKind::Internal,
                    "spotify_unauthorised",
                ),
                SpotifyError::DeviceNotFound { .. } => (
                    "The kitchen speaker isn't online for Spotify.",
                    SkillFailureKind::ResolveFailed,
                    "spotify_device_not_found",
                ),
                SpotifyError::Unreachable(_) => (
                    "Sorry, Spotify isn't reachable right now.",
                    SkillFailureKind::Internal,
                    "spotify_unreachable",
                ),
                _ => (
                    "Sorry, Spotify isn't reachable right now.",
                    SkillFailureKind::Internal,
                    "spotify_play_failed",
                ),
            };
            let mut failure = SkillFailure::new(kind, format!("{diagnostic}: {err}"))
                .with_tool("playback_control");
            // Stop is the user saying "I'm done" — silence the error
            // TTS to avoid jarring the user (same rationale as the
            // mpv-stop branch above).
            if matches!(request_action, PlaybackControlRequestAction::Stop) {
                failure.speak_error_on_failure = false;
            } else if let Some(diag) = speak_error(&ctx.state, spoken).await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
    }
}

fn playback_action_name(action: PlaybackAction) -> &'static str {
    match action {
        PlaybackAction::Pause => "pause",
        PlaybackAction::Resume => "resume",
        PlaybackAction::Stop => "stop",
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
        PlaybackAction::Restart => "restart",
        PlaybackAction::VolumeUp => "volume_up",
        PlaybackAction::VolumeDown => "volume_down",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── dispatch unit tests (Tasks 5.1–5.4) ──────────────────────────────────

    mod dispatch {
        use std::sync::Arc;

        use serde_json::json;
        use tempfile::TempDir;
        use tokio::sync::RwLock;
        use wiremock::matchers::{method, path, path_regex, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::config::{AsrFallback, Config};
        use crate::server::ServerState;
        use crate::skills::OrchestratorContext;
        use crate::spotify::{Provider, SpotifyClient};
        use radiobox_voice::skill::IntentVia;
        use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};

        use super::dispatch_playback;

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
                timer_state_path: std::env::temp_dir()
                    .join(format!("radiobox-dispatch-test-{}.json", uuid::Uuid::new_v4())),
                satellite_url: "http://127.0.0.1:9".to_string(),
                chime_file: "timer-fire.wav".to_string(),
                timers_enabled: false,
                asr_url: "http://127.0.0.1:9".to_string(),
                asr_timeout_ms: 100,
                asr_fallback: AsrFallback::GemmaText,
                activations_enabled: false,
                activations_dir: std::env::temp_dir()
                    .join(format!("radiobox-dispatch-test-act-{}", uuid::Uuid::new_v4())),
                activations_cap: 10,
                activations_max_wav_bytes: 1024,
                wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
                preferences_path: std::env::temp_dir()
                    .join(format!("radiobox-dispatch-test-prefs-{}.json", uuid::Uuid::new_v4())),
                skill_picker_enabled: false,
                skill_picker_kind: crate::skills::PickerKind::Llm,
                skill_picker_weights_path: std::path::PathBuf::from(
                    "/tmp/radiobox-test-picker-weights.json",
                ),
                skill_picker_confidence_threshold: 0.7,
                spotify_token_path: std::path::PathBuf::from(
                    "/tmp/radiobox-dispatch-test-no-token.json",
                ),
                listen_watchdog_ms: 20_000,
            }
        }

        fn resolved(action: PlaybackAction) -> ResolvedCommand {
            ResolvedCommand {
                playable: ResolvedPlayable::Playback(action),
                heard_text: action_str(action).to_string(),
            }
        }

        fn action_str(action: PlaybackAction) -> &'static str {
            match action {
                PlaybackAction::Next => "next",
                PlaybackAction::Previous => "previous",
                _ => "other",
            }
        }

        /// Build an OrchestratorContext with the Bbc provider (default) and no
        /// usable Spotify client.
        fn bbc_ctx() -> OrchestratorContext {
            let state = ServerState::new(test_config()).expect("state");
            // current_provider defaults to Bbc — no mutation needed.
            OrchestratorContext::new(state)
        }

        /// Build a wiremock-backed Spotify client and an OrchestratorContext
        /// pointing at it with current_provider set to Spotify.
        async fn spotify_ctx(
            dir: &TempDir,
            accounts: &MockServer,
            api: &MockServer,
        ) -> OrchestratorContext {
            // Write a valid token file so the client isn't degraded.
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

            // Token refresh mock (accounts server).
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

            // Device lookup mock (api server).
            Mock::given(method("GET"))
                .and(path_regex("/v1/me/player/devices"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}]
                })))
                .mount(api)
                .await;

            let spotify_client = Arc::new(
                SpotifyClient::from_token_file(token_path)
                    .with_endpoints(accounts.uri(), api.uri()),
            );

            // Construct base state then swap in our custom spotify_client and
            // set current_provider to Spotify.
            let cfg = Config {
                spotify_token_path: std::path::PathBuf::from(
                    "/tmp/radiobox-dispatch-test-no-token.json",
                ),
                listen_watchdog_ms: 20_000,
                ..test_config()
            };
            let base = ServerState::new(cfg).expect("state");
            // Unwrap the Arc so we can reconstruct with our custom client.
            let mut inner = Arc::try_unwrap(base)
                .unwrap_or_else(|_| panic!("no other Arc references at this point"));
            inner.spotify_client = spotify_client;
            inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
            OrchestratorContext::new(Arc::new(inner))
        }

        // ── BBC branch ────────────────────────────────────────────────────────

        #[tokio::test]
        async fn bbc_next_returns_graceful_refusal() {
            let ctx = bbc_ctx();
            let cmd = resolved(PlaybackAction::Next);
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("should succeed");

            // ok:true envelope
            assert_eq!(outcome.result["action"], "next");
            assert_eq!(outcome.result["status"], "not_supported_for_provider");
            assert_eq!(outcome.result["provider"], "bbc");
            assert_eq!(outcome.tool.as_deref(), Some("playback_control"));
            assert_eq!(outcome.attributed_skill, Some("playback-control"));

            // Spoken refusal — must not be silent.
            let conf = outcome.confirmation.expect("refusal must have confirmation TTS");
            assert!(
                conf.text.contains("skip"),
                "confirmation should mention 'skip': {}",
                conf.text
            );
        }

        #[tokio::test]
        async fn bbc_previous_returns_graceful_refusal() {
            let ctx = bbc_ctx();
            let cmd = resolved(PlaybackAction::Previous);
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("should succeed");

            assert_eq!(outcome.result["action"], "previous");
            assert_eq!(outcome.result["status"], "not_supported_for_provider");
            assert_eq!(outcome.result["provider"], "bbc");
            // Spoken refusal present.
            assert!(outcome.confirmation.is_some());
        }

        // ── Spotify branch ────────────────────────────────────────────────────

        #[tokio::test]
        async fn spotify_next_success_returns_silent_envelope() {
            let dir = TempDir::new().unwrap();
            let accounts = MockServer::start().await;
            let api = MockServer::start().await;

            // Mock the next endpoint returning 204 No Content.
            Mock::given(method("POST"))
                .and(path("/v1/me/player/next"))
                .and(query_param("device_id", "dev-id"))
                .respond_with(ResponseTemplate::new(204))
                .expect(1)
                .mount(&api)
                .await;

            let ctx = spotify_ctx(&dir, &accounts, &api).await;
            let cmd = resolved(PlaybackAction::Next);
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("should succeed");

            // Success envelope: ok:true, action: "next", provider: "spotify"
            assert_eq!(outcome.result["action"], "next");
            assert_eq!(outcome.result["provider"], "spotify");
            assert_eq!(outcome.tool.as_deref(), Some("playback_control"));
            assert_eq!(outcome.attributed_skill, Some("playback-control"));

            // Silent — the new track starting IS the confirmation (per D3).
            assert!(
                outcome.confirmation.is_none(),
                "Spotify next success must have no TTS confirmation"
            );
        }

        #[tokio::test]
        async fn spotify_next_no_active_session_returns_error_with_spoken_phrase() {
            let dir = TempDir::new().unwrap();
            let accounts = MockServer::start().await;
            let api = MockServer::start().await;

            // next endpoint returns 404 → NoActiveSession.
            Mock::given(method("POST"))
                .and(path("/v1/me/player/next"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&api)
                .await;

            let ctx = spotify_ctx(&dir, &accounts, &api).await;
            let cmd = resolved(PlaybackAction::Next);
            let failure = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect_err("NoActiveSession should produce a failure");

            // The spoken phrase should mention "Spotify" and "playing".
            assert!(
                failure.message.contains("spotify_no_active_session")
                    || failure.message.contains("NoActiveSession")
                    || failure.message.contains("no active"),
                "failure message should identify no-session cause: {}",
                failure.message
            );
        }

        // ── Restart branch ────────────────────────────────────────────────────

        /// Build a config pointing the resolver at a wiremock URL (dry_run=false).
        fn config_with_resolver(resolver_url: String) -> Config {
            Config {
                dry_run: false,
                resolver_url,
                ..test_config()
            }
        }

        /// BBC ctx with resolver pointed at a wiremock server for /state and /seek.
        fn bbc_ctx_with_resolver(resolver_url: String) -> OrchestratorContext {
            let state = ServerState::new(config_with_resolver(resolver_url)).expect("state");
            OrchestratorContext::new(state)
        }

        fn restart_resolved() -> ResolvedCommand {
            ResolvedCommand {
                playable: ResolvedPlayable::Playback(PlaybackAction::Restart),
                heard_text: "restart".to_string(),
            }
        }

        #[tokio::test]
        async fn spotify_restart_success_returns_silent_envelope() {
            let dir = TempDir::new().unwrap();
            let accounts = MockServer::start().await;
            let api = MockServer::start().await;

            Mock::given(method("PUT"))
                .and(path("/v1/me/player/seek"))
                .and(query_param("position_ms", "0"))
                .and(query_param("device_id", "dev-id"))
                .respond_with(ResponseTemplate::new(204))
                .expect(1)
                .mount(&api)
                .await;

            let ctx = spotify_ctx(&dir, &accounts, &api).await;
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("should succeed");

            assert_eq!(outcome.result["action"], "restart");
            assert_eq!(outcome.result["provider"], "spotify");
            assert!(
                outcome.confirmation.is_none(),
                "Spotify restart success must be silent (the track restarting is the confirmation)"
            );
        }

        #[tokio::test]
        async fn spotify_restart_no_active_session_returns_spoken_error() {
            let dir = TempDir::new().unwrap();
            let accounts = MockServer::start().await;
            let api = MockServer::start().await;

            Mock::given(method("PUT"))
                .and(path("/v1/me/player/seek"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&api)
                .await;

            let ctx = spotify_ctx(&dir, &accounts, &api).await;
            let cmd = restart_resolved();
            let failure = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect_err("NoActiveSession should produce a failure");

            assert!(
                failure.message.contains("no_active_session")
                    || failure.message.contains("NoActiveSession"),
                "failure message should identify the cause: {}",
                failure.message
            );
        }

        #[tokio::test]
        async fn bbc_restart_on_idle_returns_refusal() {
            let resolver = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/state"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
                .mount(&resolver)
                .await;

            let ctx = bbc_ctx_with_resolver(resolver.uri());
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("idle should return ok envelope with refusal");

            assert_eq!(outcome.result["action"], "restart");
            assert_eq!(outcome.result["status"], "nothing_playing");
            let conf = outcome.confirmation.expect("refusal must speak");
            assert!(conf.text.contains("nothing"), "spoken: {}", conf.text);
        }

        #[tokio::test]
        async fn bbc_restart_on_demand_seeks_to_zero() {
            let resolver = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/state"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "state": "playing",
                    "title": "Desert Island Discs",
                    "source": "tier3",
                    // No stationId -> on-demand path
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

            let ctx = bbc_ctx_with_resolver(resolver.uri());
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("on-demand restart should succeed");

            assert_eq!(outcome.result["action"], "restart");
            assert_eq!(outcome.result["provider"], "bbc");
            assert_eq!(outcome.result["kind"], "on_demand");
            assert!(
                outcome.confirmation.is_none(),
                "on-demand restart success is silent"
            );
        }

        #[tokio::test]
        async fn bbc_restart_live_seeks_back_to_programme_start() {
            // The currently-airing programme started 10 minutes ago.
            let now = chrono::Utc::now();
            let prog_start = now - chrono::Duration::minutes(10);
            let prog_end = prog_start + chrono::Duration::hours(1);

            let resolver = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/state"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "state": "playing",
                    "title": "Radio 4",
                    "source": "tier2",
                    "stationId": "bbc_radio_fourfm",
                })))
                .mount(&resolver)
                .await;
            // Schedule lookup — orchestrator hits today's date.
            Mock::given(method("GET"))
                .and(path_regex(r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "programmes": [{
                        "pid": "m000abc",
                        "title": "PM",
                        "start_time": prog_start.to_rfc3339(),
                        "end_time": prog_end.to_rfc3339(),
                    }],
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

            let ctx = bbc_ctx_with_resolver(resolver.uri());
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("live restart should succeed");

            assert_eq!(outcome.result["action"], "restart");
            assert_eq!(outcome.result["provider"], "bbc");
            assert_eq!(outcome.result["kind"], "live");
            assert_eq!(outcome.result["programme_title"], "PM");
            let conf = outcome.confirmation.expect("live restart speaks programme title");
            assert!(
                conf.text.contains("PM"),
                "spoken should mention programme: {}",
                conf.text
            );
        }

        #[tokio::test]
        async fn bbc_restart_live_out_of_buffer_returns_refusal() {
            let now = chrono::Utc::now();
            let prog_start = now - chrono::Duration::hours(5);
            let prog_end = prog_start + chrono::Duration::hours(6);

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
                .and(path_regex(r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "programmes": [{
                        "pid": "m000abc",
                        "title": "Long Strand",
                        "start_time": prog_start.to_rfc3339(),
                        "end_time": prog_end.to_rfc3339(),
                    }],
                })))
                .mount(&resolver)
                .await;
            Mock::given(method("POST"))
                .and(path("/seek"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "ok": false,
                    "error": { "kind": "seek_out_of_buffer", "buffered_s": 2000 },
                })))
                .mount(&resolver)
                .await;

            let ctx = bbc_ctx_with_resolver(resolver.uri());
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("out-of-buffer should return refusal envelope");

            assert_eq!(outcome.result["status"], "rewind_out_of_buffer");
            let conf = outcome.confirmation.expect("refusal speaks");
            assert!(
                conf.text.contains("rewind"),
                "spoken should mention rewind limitation: {}",
                conf.text
            );
        }

        // ── Volume branch ─────────────────────────────────────────────────────

        fn volume_up_resolved() -> ResolvedCommand {
            ResolvedCommand {
                playable: ResolvedPlayable::Playback(PlaybackAction::VolumeUp),
                heard_text: "louder".to_string(),
            }
        }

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
                SpotifyClient::from_token_file(token_path)
                    .with_endpoints(accounts.uri(), api.uri()),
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
            assert!(outcome.confirmation.is_none(), "volume success must be silent");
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
            assert!(outcome.confirmation.is_none(), "BBC volume success must be silent");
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

        #[tokio::test]
        async fn bbc_restart_live_schedule_unavailable_returns_refusal() {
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
                .and(path_regex(r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$"))
                .respond_with(ResponseTemplate::new(503).set_body_json(json!({
                    "error": { "kind": "vpn_unavailable", "message": "..." }
                })))
                .mount(&resolver)
                .await;

            let ctx = bbc_ctx_with_resolver(resolver.uri());
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("schedule fail should return refusal envelope");

            assert_eq!(outcome.result["status"], "schedule_unavailable");
            let conf = outcome.confirmation.expect("refusal speaks");
            assert!(
                conf.text.contains("programme") || conf.text.contains("start"),
                "spoken should mention programme/start: {}",
                conf.text
            );
        }

        /// Should-address 4: midnight UTC fallback for BBC live restart.
        ///
        /// When today's schedule has no programme matching "now", the orchestrator
        /// must fall back to yesterday's schedule and find a spanning programme there.
        /// This covers BBC programmes that start before midnight UTC and end after it.
        #[tokio::test]
        async fn bbc_restart_live_programme_spanning_midnight_found_in_yesterday_schedule() {
            let now = chrono::Utc::now();
            let today = now.date_naive();
            // A programme that started 30 minutes ago yesterday (in UTC terms,
            // so its start_time is in yesterday's date) and ends 30 minutes from now.
            // We construct this by placing start = now-30min and end = now+30min,
            // then returning start from yesterday's schedule endpoint and an empty
            // programmes list from today's schedule endpoint.
            let prog_start = now - chrono::Duration::minutes(30);
            let prog_end = now + chrono::Duration::minutes(30);
            let yesterday = today.pred_opt().unwrap_or(today);

            let resolver = MockServer::start().await;

            // Resolver state: live radio.
            Mock::given(method("GET"))
                .and(path("/state"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "state": "playing",
                    "stationId": "bbc_radio_fourfm",
                })))
                .mount(&resolver)
                .await;

            // Today's schedule: no programmes (empty list).
            let today_path = format!("/schedules/bbc_radio_fourfm/{}", today.format("%Y-%m-%d"));
            Mock::given(method("GET"))
                .and(path(&today_path))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "programmes": [],
                })))
                .mount(&resolver)
                .await;

            // Yesterday's schedule: one programme spanning midnight UTC.
            let yesterday_path = format!("/schedules/bbc_radio_fourfm/{}", yesterday.format("%Y-%m-%d"));
            Mock::given(method("GET"))
                .and(path(&yesterday_path))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "programmes": [{
                        "pid": "m000midnight",
                        "title": "Late Night Jazz",
                        "start_time": prog_start.to_rfc3339(),
                        "end_time": prog_end.to_rfc3339(),
                    }],
                })))
                .mount(&resolver)
                .await;

            // Seek succeeds.
            Mock::given(method("POST"))
                .and(path("/seek"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "ok": true,
                    "rewound_s": 1800,
                })))
                .expect(1)
                .mount(&resolver)
                .await;

            let ctx = bbc_ctx_with_resolver(resolver.uri());
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("midnight fallback restart should succeed");

            assert_eq!(outcome.result["action"], "restart");
            assert_eq!(outcome.result["provider"], "bbc");
            assert_eq!(outcome.result["kind"], "live");
            assert_eq!(outcome.result["programme_title"], "Late Night Jazz");
            let conf = outcome.confirmation.expect("live restart speaks programme title");
            assert!(
                conf.text.contains("Late Night Jazz"),
                "spoken should mention programme title: {}",
                conf.text
            );
        }

        /// Should-address 3: resolver_unavailable is distinct from nothing_playing.
        /// When the resolver /state endpoint is unreachable, the orchestrator must
        /// return status:"resolver_unavailable" (not "nothing_playing") so callers
        /// can distinguish a network fault from an idle player.
        #[tokio::test]
        async fn bbc_restart_resolver_unreachable_returns_resolver_unavailable() {
            // Point the context at a port that refuses connections.
            let ctx = bbc_ctx_with_resolver("http://127.0.0.1:1".to_string());
            let cmd = restart_resolved();
            let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
                .await
                .expect("resolver unreachable should return refusal envelope, not Err");

            assert_eq!(
                outcome.result["status"], "resolver_unavailable",
                "unreachable resolver must yield resolver_unavailable, got: {}",
                outcome.result
            );
            let conf = outcome.confirmation.expect("resolver unavailable must speak");
            assert!(
                conf.text.contains("reach") || conf.text.contains("player"),
                "spoken should mention reaching the player: {}",
                conf.text
            );
        }
    }

    fn match_action(text: &str) -> PlaybackAction {
        let resolved = PlaybackControlSkill::match_regex(&Utterance::text(text)).expect("match");
        match resolved.playable {
            ResolvedPlayable::Playback(a) => a,
            other => panic!("expected Playback, got {:?}", other),
        }
    }

    #[test]
    fn pause_resume_stop() {
        assert_eq!(match_action("pause"), PlaybackAction::Pause);
        assert_eq!(match_action("resume"), PlaybackAction::Resume);
        assert_eq!(match_action("stop"), PlaybackAction::Stop);
        // `bye` is a common ASR mishearing of "stop" after the wake
        // phrase strips. Punctuation is stripped by normalise_utterance.
        assert_eq!(match_action("bye"), PlaybackAction::Stop);
        assert_eq!(match_action("bye!"), PlaybackAction::Stop);
    }

    #[test]
    fn next_louder_quieter() {
        assert_eq!(match_action("next"), PlaybackAction::Next);
        assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("quieter"), PlaybackAction::VolumeDown);
    }

    #[test]
    fn rejects_non_playback() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play radio 4")).is_none());
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("set a five minute timer"))
                .is_none()
        );
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("stop everything")).is_none()
        );
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(PlaybackControlSkill::new().id(), "playback-control");
    }

    #[test]
    fn previous_variants() {
        assert_eq!(match_action("previous"), PlaybackAction::Previous);
        assert_eq!(match_action("previous track"), PlaybackAction::Previous);
        assert_eq!(match_action("go back"), PlaybackAction::Previous);
    }

    #[test]
    fn restart_variants() {
        assert_eq!(match_action("restart"), PlaybackAction::Restart);
        assert_eq!(match_action("restart the track"), PlaybackAction::Restart);
        assert_eq!(match_action("restart the episode"), PlaybackAction::Restart);
        assert_eq!(match_action("restart the programme"), PlaybackAction::Restart);
        assert_eq!(match_action("restart track"), PlaybackAction::Restart);
        assert_eq!(match_action("rewind to the beginning"), PlaybackAction::Restart);
        assert_eq!(match_action("rewind to the start"), PlaybackAction::Restart);
        assert_eq!(match_action("start over"), PlaybackAction::Restart);
        assert_eq!(match_action("play again"), PlaybackAction::Restart);
        assert_eq!(match_action("play it again"), PlaybackAction::Restart);
    }

    #[test]
    fn rejects_non_playback_anchors() {
        // Anchored regexes must not fire on partial-word utterances.
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("next radio show")).is_none());
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play radio 4")).is_none());
        // `^play (?:it )?again$` must reject trailing content.
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play again Radio 4")).is_none());
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play it again Sam")).is_none());
    }

    // §3.1 — jarvis-prefixed verbs must regex-claim regardless of whether the
    // wake-phrase strip ran upstream. These inputs arrive via /say and corpus
    // replay without the wakeword pipeline, so FILLER_LEAD_RE must handle them.
    #[test]
    fn jarvis_prefixed_stop_variants() {
        assert_eq!(match_action("Jarvis, stop."), PlaybackAction::Stop);
        assert_eq!(match_action("Jarvis stop"), PlaybackAction::Stop);
    }

    #[test]
    fn jarvis_prefixed_pause() {
        assert_eq!(match_action("jarvis pause"), PlaybackAction::Pause);
    }

    #[test]
    fn jarvis_prefixed_volume_and_next() {
        assert_eq!(match_action("jarvis louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("jarvis next"), PlaybackAction::Next);
    }

    // §3.2 — mid-utterance j-word must NOT match. The regex is anchored (^),
    // but this test guards against over-reach: "play java tutorial" starts
    // with "play", not a j-word, so it should still be rejected.
    #[test]
    fn jword_mid_utterance_does_not_match() {
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("play java tutorial")).is_none(),
            "j-word in mid-utterance must not claim as playback-control"
        );
    }

    // §3.4 — covers specs/skill-routing/spec.md scenario "Whisper j-word
    // mishearing also strips". The wake-phrase strip's fallback branch
    // matches `j\w+`; the FILLER_LEAD_RE alternation enumerates the family
    // members so /say and corpus-replay paths produce the same normalised
    // utterance whether Whisper transcribed "jarvis" or one of its
    // routine mishearings.
    #[test]
    fn jword_whisper_mishearings() {
        assert_eq!(match_action("java pause"), PlaybackAction::Pause);
        assert_eq!(match_action("jevis louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("jericho next"), PlaybackAction::Next);
    }

    // §3.5 — covers specs/skill-routing/spec.md scenario "Wakeword path is
    // unchanged by this normalisation". On the production wakeword path
    // `wake_phrase::strip` has already removed the wake-word upstream, so
    // the per-skill normaliser sees the bare verb. The new j-word branch
    // in FILLER_LEAD_RE must be a no-op for those inputs.
    #[test]
    fn jword_strip_is_noop_when_already_stripped() {
        assert_eq!(match_action("stop"), PlaybackAction::Stop);
        assert_eq!(match_action("pause"), PlaybackAction::Pause);
        assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
    }
}
