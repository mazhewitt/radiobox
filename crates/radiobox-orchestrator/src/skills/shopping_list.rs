//! ShoppingListSkill — `add X to the shopping list` style phrases. Today
//! the path is LLM-only; this regex fast-paths the obvious phrasing.
//!
//! Owns its dispatch directly: normalises the item, sends to the
//! WhatsApp bridge via `execute_add_to_shopping_list`, then speaks the
//! confirmation after the bridge acknowledges. Failure is mapped to
//! `SkillFailure` with `speak_error_on_failure = true` so post_listen
//! speaks the kind-specific error TTS.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use radiobox_common::skill_prompts::{shopping_list_tools, SHOPPING_LIST_PROMPT_FRAGMENT};
use regex::Regex;
use serde_json::Value;

use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::{app_error_to_skill_failure, execute_add_to_shopping_list};

static ADD_TO_LIST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^add (?P<item>.+?) to (?:the |my )?shopping list$").unwrap()
});

pub struct ShoppingListSkill;

impl ShoppingListSkill {
    pub fn new() -> Self {
        Self
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        let text = utt.text.trim();
        let caps = ADD_TO_LIST_RE.captures(text)?;
        let item = caps.name("item")?.as_str().trim().to_string();
        if item.is_empty() {
            return None;
        }
        Some(ResolvedCommand {
            playable: ResolvedPlayable::AddToShoppingList(item),
            heard_text: text.to_string(),
        })
    }
}

impl Default for ShoppingListSkill {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for ShoppingListSkill {
    fn id(&self) -> &'static str {
        "shopping-list"
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        Some(dispatch_shopping_list(ctx, &resolved, IntentVia::Regex).await)
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(SHOPPING_LIST_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        shopping_list_tools()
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
        attributed_skill: Some("shopping-list"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched_item(text: &str) -> Option<String> {
        let resolved = ShoppingListSkill::match_regex(&Utterance::text(text))?;
        match resolved.playable {
            ResolvedPlayable::AddToShoppingList(item) => Some(item),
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
