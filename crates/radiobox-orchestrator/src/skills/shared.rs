//! Shared helpers for shadow skill implementations.
//!
//! Each closed-vocab skill in S4 follows the same dispatch pattern: take a
//! `ResolvedCommand` produced by `try_match` (or built from a parsed
//! `Command`), delegate to `http::execute_voice_resolved_command`, and map
//! the result into a `SkillOutcome`. This module factors out that boilerplate.

use radiobox_voice::skill::{IntentVia, SkillFailure, SkillOutcome};
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use serde_json::{json, Value};

use super::OrchestratorContext;
use crate::http::{
    app_error_to_skill_failure, execute_voice_resolved_command, resolved_tool_name,
    should_unpause_after,
};

/// voice-timers §4.6 (chime context override, Decision 4): while a chime
/// is firing, "stop" silences the alarm rather than the radio. Both
/// `PlaybackControlSkill` (regex path) and `BbcSkill` (LLM path) call
/// this before dispatching so the behaviour is consistent regardless of
/// how the stop reached us.
pub(crate) async fn chime_override_for_stop(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
) -> Option<SkillOutcome> {
    if !matches!(
        resolved.playable,
        ResolvedPlayable::Playback(PlaybackAction::Stop)
    ) {
        return None;
    }
    if !ctx.state.chime.is_active() {
        return None;
    }
    ctx.state.chime.silence().await;
    Some(SkillOutcome {
        via: IntentVia::Regex,
        tool: Some("silence_chime".to_string()),
        result: json!({
            "command": "silence_chime",
            "heard_text": resolved.heard_text,
        }),
        confirmation: None,
        activation_args: json!({}),
        should_unpause_after: false,
    })
}

/// Delegate to the legacy dispatcher and pack the result into a
/// `SkillOutcome` or `SkillFailure`. `confirmation` is `None` because the
/// legacy path already spoke (this stays the case until `post_listen`'s
/// rewire flips control to honour `SkillOutcome.confirmation`).
pub(crate) async fn dispatch_via_legacy(
    ctx: &OrchestratorContext,
    resolved: ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let activation_args = activation_args_for(&resolved);
    let tool = Some(resolved_tool_name(&resolved).to_string());
    let unpause = should_unpause_after(&resolved.playable);
    match execute_voice_resolved_command(&ctx.state, &resolved).await {
        Ok(result) => Ok(SkillOutcome {
            via,
            tool,
            result,
            confirmation: None,
            activation_args,
            should_unpause_after: unpause,
        }),
        Err(err) => {
            let mut failure = app_error_to_skill_failure(err.source);
            failure.speak_error_on_failure = err.speak_error_on_failure;
            Err(failure)
        }
    }
}

/// Build the structured `args` value for an activation record. Mirrors the
/// `activation_args_from_resolved` helper in `http.rs` — duplicated rather
/// than re-exported because the http version stays tied to the legacy
/// dispatch path until §4.7 consolidates both.
pub(crate) fn activation_args_for(resolved: &ResolvedCommand) -> Value {
    use radiobox_voice::PlaybackAction;
    match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => json!({ "station": id }),
        ResolvedPlayable::Audio(name) => json!({ "name": name }),
        ResolvedPlayable::Search(query) => json!({ "query": query }),
        ResolvedPlayable::Playback(action) => {
            let s = match action {
                PlaybackAction::Pause => "pause",
                PlaybackAction::Resume => "resume",
                PlaybackAction::Stop => "stop",
                PlaybackAction::VolumeUp => "volume_up",
                PlaybackAction::VolumeDown => "volume_down",
                PlaybackAction::Next => "next",
                PlaybackAction::Previous => "previous",
            };
            json!({ "action": s })
        }
        ResolvedPlayable::NowPlaying => json!({}),
        ResolvedPlayable::AddToShoppingList(item) => json!({ "item": item }),
        ResolvedPlayable::StartTimer { duration_secs } => json!({ "duration_secs": duration_secs }),
        ResolvedPlayable::CancelTimer => json!({}),
        ResolvedPlayable::PauseTimer => json!({}),
        ResolvedPlayable::ResumeTimer => json!({}),
        ResolvedPlayable::ExtendTimer { delta_secs } => json!({ "delta_secs": delta_secs }),
        ResolvedPlayable::QueryTimer => json!({}),
        ResolvedPlayable::StopEverything => json!({}),
    }
}
