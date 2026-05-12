//! ShoppingListSkill — `add X to the shopping list` style phrases. Today
//! the path is LLM-only; this regex fast-paths the obvious phrasing.
//!
//! Owns its dispatch directly: normalises the item, sends to the
//! WhatsApp bridge via `execute_add_to_shopping_list`, then speaks the
//! confirmation after the bridge acknowledges. Failure is mapped to
//! `SkillFailure` with `speak_error_on_failure = true` so post_listen
//! speaks the kind-specific error TTS.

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
use crate::http::{app_error_to_skill_failure, execute_add_to_shopping_list};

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
            let payload = m.downcast::<ShoppingListMatch>().map_err(|_| {
                SkillFailure::new(
                    SkillFailureKind::Internal,
                    "ShoppingListSkill received an unexpected SkillMatch payload",
                )
            })?;
            dispatch_shopping_list(ctx, &payload.resolved, IntentVia::Regex).await
        })
    }
}

/// Dispatch a pre-resolved shopping-list add. Exposed so `BbcSkill` can
/// call it when the LLM returns `add_to_shopping_list` from open-vocab
/// audio.
pub(crate) async fn dispatch_shopping_list(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let raw_item = match &resolved.playable {
        ResolvedPlayable::AddToShoppingList(s) => s.clone(),
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_shopping_list received non-shopping playable: {other:?}"),
            ))
        }
    };

    let mut result = execute_add_to_shopping_list(&ctx.state, &raw_item)
        .await
        .map_err(app_error_to_skill_failure)?;

    // Deferred speech: only speak success once the bridge has acknowledged.
    let item = result
        .get("item")
        .and_then(Value::as_str)
        .unwrap_or(raw_item.as_str())
        .to_string();
    let confirmation = format!("added {item}");
    let tts = dispatch_confirmation(&ctx.state, &confirmation).await;
    if let Some(tts) = tts {
        let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
        if let Value::Object(map) = &mut result {
            map.insert("tts".to_string(), diag);
        }
    }

    Ok(SkillOutcome {
        via,
        tool: Some("add_to_shopping_list".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        should_unpause_after: false,
    })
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
