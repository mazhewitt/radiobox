//! NowPlayingSkill — "what's playing", "what's on" and a few common
//! variants. Owns its regex (today the now-playing path is LLM-only;
//! adding a fast-path regex is one of S4's wins). Shadow implementation
//! (S2 §4); production wiring lands with §4.7.

use std::sync::LazyLock;

use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillMatch, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;

use super::shared::dispatch_via_legacy;
use super::OrchestratorContext;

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
            let Ok(payload) = m.downcast::<NowPlayingMatch>() else {
                return SkillOutcome {
                    via: IntentVia::None,
                    result: serde_json::json!({
                        "error": "NowPlayingSkill received an unexpected SkillMatch payload"
                    }),
                    confirmation: None,
                    activation_args: serde_json::Value::Null,
                };
            };
            dispatch_via_legacy(ctx, payload.resolved, IntentVia::Regex).await
        })
    }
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
