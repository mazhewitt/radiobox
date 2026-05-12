//! PlaybackControlSkill — bare playback verbs (pause, stop, resume, next,
//! louder/quieter). Owns its dispatch directly: applies the chime override
//! when active, then calls `http::execute_playback_control` (which is
//! shared with the post_tool path) and wraps the result.

use std::sync::LazyLock;

use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillFailure, SkillFailureKind, SkillMatch,
    SkillOutcome, Utterance,
};
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::json;

use super::shared::{chime_override_for_stop, normalise_utterance};
use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::{app_error_to_skill_failure, execute_playback_control};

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
        mk(r"^stop$", PlaybackAction::Stop),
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
    ]
});

#[derive(Debug, Clone)]
pub struct PlaybackMatch {
    pub resolved: ResolvedCommand,
}

pub struct PlaybackControlSkill;

impl PlaybackControlSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for PlaybackControlSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for PlaybackControlSkill {
    fn id(&self) -> &'static str {
        "playback-control"
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        for entry in PLAYBACK_PATTERNS.iter() {
            if entry.regex.is_match(&normalised) {
                return Some(SkillMatch::new(PlaybackMatch {
                    resolved: ResolvedCommand {
                        playable: ResolvedPlayable::Playback(entry.action),
                        heard_text: utt.text.trim().to_string(),
                    },
                }));
            }
        }
        None
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            let payload = m.downcast::<PlaybackMatch>().map_err(|_| {
                SkillFailure::new(
                    SkillFailureKind::Internal,
                    "PlaybackControlSkill received an unexpected SkillMatch payload",
                )
            })?;
            dispatch_playback(ctx, &payload.resolved, IntentVia::Regex).await
        })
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
    let (request_action, confirmation_text) = match action {
        PlaybackAction::Pause => (PlaybackControlRequestAction::Pause, "Paused"),
        PlaybackAction::Resume => (PlaybackControlRequestAction::Resume, "Resumed playback"),
        PlaybackAction::Stop => (PlaybackControlRequestAction::Stop, "Stopped"),
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::PlaybackFailed,
                format!("unsupported playback_control action: {other:?}"),
            )
            .with_tool("playback_control"))
        }
    };

    // Concurrent confirmation + playback (preserves the legacy
    // execute_voice_post_action latency win).
    let (playback_result, tts) = tokio::join!(
        execute_playback_control(&ctx.state, request_action),
        dispatch_confirmation(&ctx.state, confirmation_text),
    );
    let playback = playback_result.map_err(app_error_to_skill_failure)?;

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
    })
}

fn playback_action_name(action: PlaybackAction) -> &'static str {
    match action {
        PlaybackAction::Pause => "pause",
        PlaybackAction::Resume => "resume",
        PlaybackAction::Stop => "stop",
        PlaybackAction::VolumeUp => "volume_up",
        PlaybackAction::VolumeDown => "volume_down",
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn match_action(text: &str) -> PlaybackAction {
        let skill = PlaybackControlSkill::new();
        let m = skill.try_match(&Utterance::text(text)).expect("match");
        let p = m.downcast_ref::<PlaybackMatch>().expect("payload");
        match &p.resolved.playable {
            ResolvedPlayable::Playback(a) => *a,
            other => panic!("expected Playback, got {:?}", other),
        }
    }

    #[test]
    fn pause_resume_stop() {
        assert_eq!(match_action("pause"), PlaybackAction::Pause);
        assert_eq!(match_action("resume"), PlaybackAction::Resume);
        assert_eq!(match_action("stop"), PlaybackAction::Stop);
    }

    #[test]
    fn next_louder_quieter() {
        assert_eq!(match_action("next"), PlaybackAction::Next);
        assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("quieter"), PlaybackAction::VolumeDown);
    }

    #[test]
    fn rejects_non_playback() {
        let skill = PlaybackControlSkill::new();
        assert!(skill.try_match(&Utterance::text("play radio 4")).is_none());
        assert!(skill
            .try_match(&Utterance::text("set a five minute timer"))
            .is_none());
        assert!(skill
            .try_match(&Utterance::text("stop everything"))
            .is_none());
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(PlaybackControlSkill::new().id(), "playback-control");
    }
}
