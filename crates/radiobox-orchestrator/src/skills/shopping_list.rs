//! ShoppingListSkill — `add X to the shopping list` style phrases. Today
//! the path is LLM-only; this regex fast-paths the obvious phrasing.
//! Shadow implementation (S2 §4); production wiring lands with §4.7.
//!
//! The LLM fallback for items that don't match the regex stays in the
//! `BbcSkill` (fallthrough) path for now — when the LLM produces
//! `AddToShoppingList`, the legacy dispatcher handles it via
//! `execute_add_to_shopping_list`. Per-skill LLM fallback is a follow-up.

use std::sync::LazyLock;

use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillMatch, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;

use super::shared::dispatch_via_legacy;
use super::OrchestratorContext;

static ADD_TO_LIST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^add (?P<item>.+?) to (?:the |my )?shopping list$").unwrap()
});

#[derive(Debug, Clone)]
pub struct ShoppingListMatch {
    pub resolved: ResolvedCommand,
}

pub struct ShoppingListSkill;

impl ShoppingListSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ShoppingListSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for ShoppingListSkill {
    fn id(&self) -> &'static str {
        "shopping-list"
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        let text = utt.text.trim();
        let caps = ADD_TO_LIST_RE.captures(text)?;
        let item = caps.name("item")?.as_str().trim().to_string();
        if item.is_empty() {
            return None;
        }
        Some(SkillMatch::new(ShoppingListMatch {
            resolved: ResolvedCommand {
                playable: ResolvedPlayable::AddToShoppingList(item),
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
            let Ok(payload) = m.downcast::<ShoppingListMatch>() else {
                return SkillOutcome {
                    via: IntentVia::None,
                    result: serde_json::json!({
                        "error": "ShoppingListSkill received an unexpected SkillMatch payload"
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

    fn matched_item(text: &str) -> Option<String> {
        let m = ShoppingListSkill::new().try_match(&Utterance::text(text))?;
        let p = m.downcast_ref::<ShoppingListMatch>()?;
        match &p.resolved.playable {
            ResolvedPlayable::AddToShoppingList(item) => Some(item.clone()),
            _ => None,
        }
    }

    #[test]
    fn captures_item_with_definite_article() {
        assert_eq!(
            matched_item("add oat milk to the shopping list"),
            Some("oat milk".to_string())
        );
    }

    #[test]
    fn captures_item_with_my_qualifier() {
        assert_eq!(
            matched_item("add eggs to my shopping list"),
            Some("eggs".to_string())
        );
    }

    #[test]
    fn captures_item_without_article() {
        assert_eq!(
            matched_item("add bread to shopping list"),
            Some("bread".to_string())
        );
    }

    #[test]
    fn rejects_unrelated() {
        assert!(matched_item("play radio 4").is_none());
        assert!(matched_item("what's playing").is_none());
        assert!(matched_item("add five minutes").is_none());
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(ShoppingListSkill::new().id(), "shopping-list");
    }
}
