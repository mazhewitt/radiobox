//! NowPlayingSkill — "what's playing", "what's on" and a few common
//! variants. Owns its dispatch: queries the resolver's playback-state,
//! merges with `ServerState.last_playback`, and returns the snapshot.

use std::sync::LazyLock;

use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillFailure, SkillFailureKind, SkillMatch,
    SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::Value;

use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::map_resolver_error_for_skill;
use crate::resolve;

static NOW_PLAYING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:what(?:'s| is) (?:playing|on)(?: now| right now)?|what am i listening to|now playing)$",
    )
    .unwrap()
});

#[derive(Debug, Clone)]
pub struct NowPlayingMatch {
    pub resolved: ResolvedCommand,
}

pub struct NowPlayingSkill;

impl NowPlayingSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for NowPlayingSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for NowPlayingSkill {
    fn id(&self) -> &'static str {
        "now-playing"
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        let text = utt.text.trim();
        if !NOW_PLAYING_RE.is_match(text) {
            return None;
        }
        Some(SkillMatch::new(NowPlayingMatch {
            resolved: ResolvedCommand {
                playable: ResolvedPlayable::NowPlaying,
                heard_text: text.to_string(),
            },
        }))
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            let payload = m.downcast::<NowPlayingMatch>().map_err(|_| {
                SkillFailure::new(
                    SkillFailureKind::Internal,
                    "NowPlayingSkill received an unexpected SkillMatch payload",
                )
            })?;
            dispatch_now_playing(ctx, &payload.resolved, IntentVia::Regex).await
        })
    }
}

/// Dispatch a pre-resolved now-playing command. Exposed so `BbcSkill` can
/// call it when the LLM returns `now_playing` from open-vocab audio.
pub(crate) async fn dispatch_now_playing(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let envelope: Value = resolve::playback_state(ctx.state.config.as_ref())
        .await
        .map_err(|err| map_resolver_error_for_skill("now_playing", err.to_string()))?;

    let mut current = ctx.state.last_playback.read().await.clone();
    if let Some(s) = envelope.get("state").and_then(Value::as_str) {
        current.state = s.to_string();
    }
    if let Some(t) = envelope.get("title").and_then(Value::as_str) {
        current.title = Some(t.to_string());
    }
    if let Some(src) = envelope.get("source").and_then(Value::as_str) {
        current.source = Some(src.to_string());
    }
    if let Some(tier) = envelope.get("tier").and_then(Value::as_str) {
        current.tier = Some(tier.to_string());
    }
    current.media_time = envelope.get("position_s").and_then(Value::as_f64);
    current.duration = envelope.get("duration_s").and_then(Value::as_f64);

    let mut result =
        serde_json::to_value(current.clone()).expect("now playing state should serialize");

    let confirmation = now_playing_confirmation_text(&result);
    let tts = dispatch_confirmation(&ctx.state, &confirmation).await;
    if let Some(tts) = tts {
        let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
        result["tts"] = diag;
    }

    Ok(SkillOutcome {
        via,
        tool: Some("now_playing".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        should_unpause_after: true,
    })
}

fn now_playing_confirmation_text(result: &Value) -> String {
    if let Some(title) = result
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
    {
        return format!("Now playing {title}");
    }
    if let Some(state) = result
        .get("state")
        .and_then(Value::as_str)
        .filter(|state| !state.is_empty())
    {
        return format!("Playback is {state}");
    }
    "Here is the current playback state".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(text: &str) -> bool {
        NowPlayingSkill::new()
            .try_match(&Utterance::text(text))
            .is_some()
    }

    #[test]
    fn recognised_phrases() {
        assert!(matches("what's playing"));
        assert!(matches("what is playing"));
        assert!(matches("what's on"));
        assert!(matches("what's playing now"));
        assert!(matches("what am I listening to"));
        assert!(matches("now playing"));
    }

    #[test]
    fn rejects_unrelated() {
        assert!(!matches("play radio 4"));
        assert!(!matches("pause"));
        assert!(!matches("stop everything"));
        assert!(!matches("set a five minute timer"));
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(NowPlayingSkill::new().id(), "now-playing");
    }
}
