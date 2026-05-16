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
    // S3: parser/schema cover all seven PlaybackAction values, but resolver
    // hooks for volume_up / volume_down / next / previous are a follow-up
    // slice. Short-circuit those four to a structured "recognised but not
    // yet wired" outcome — no TTS confirmation, no execute call. The
    // activations row still captures `tool=playback_control` + the action,
    // so future hookup work has a corpus to point at.
    let (request_action, confirmation_text) = match action {
        PlaybackAction::Pause => (PlaybackControlRequestAction::Pause, "Paused"),
        PlaybackAction::Resume => (PlaybackControlRequestAction::Resume, "Resumed playback"),
        PlaybackAction::Stop => (PlaybackControlRequestAction::Stop, "Stopped"),
        PlaybackAction::VolumeUp
        | PlaybackAction::VolumeDown
        | PlaybackAction::Next
        | PlaybackAction::Previous
        | PlaybackAction::Restart => {
            return Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "heard_text": resolved.heard_text,
                    "action": action_name,
                    "status": "unsupported",
                    "reason": "resolver hook not yet implemented",
                }),
                confirmation: None,
                activation_args: super::shared::activation_args_for(resolved),
                should_unpause_after: false,
                attributed_skill: Some("playback-control"),
            });
        }
    };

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

    Ok(SkillOutcome {
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        should_unpause_after: false,
        attributed_skill: Some("playback-control"),
    })
}

/// Spotify branch of dispatch_playback. Maps pause/stop to Spotify's
/// pause, resume to resume; volume/next/previous stay unsupported (same
/// shape as the BBC branch today). Errors map to spoken phrases per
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

    let result = match request_action {
        PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop => {
            ctx.state.spotify_client.pause().await
        }
        PlaybackControlRequestAction::Resume => ctx.state.spotify_client.resume().await,
        _ => {
            // Volume / Next / Previous on Spotify are out of MVP scope
            // (deferred in proposal Non-Goals).
            return Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "heard_text": resolved.heard_text,
                    "action": action_name,
                    "status": "unsupported",
                    "reason": "spotify volume/skip not yet implemented",
                    "source": "spotify",
                }),
                confirmation: None,
                activation_args: super::shared::activation_args_for(resolved),
                should_unpause_after: false,
                attributed_skill: Some("playback-control"),
            });
        }
    };

    match result {
        Ok(()) => Ok(SkillOutcome {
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
            should_unpause_after: false,
            attributed_skill: Some("playback-control"),
        }),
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
}
