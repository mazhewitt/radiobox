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
use radiobox_common::skill_prompts::{shopping_list_tools, SHOPPING_LIST_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::Value;

use super::scoped_extract::{classify_voice_error, scoped_extract};
use super::shopping_item_gate::Gated;
use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::{app_error_to_skill_failure, execute_add_to_shopping_list};

/// Scoped LLM-call system prompt for ShoppingListSkill: universal
/// preamble (heard_text contract + wake-phrase rule) plus the
/// shopping-list per-skill fragment, with no cross-skill rules. Sent only
/// when the picker routes here for paraphrases the `ADD_TO_LIST_RE`
/// regex doesn't catch. With the picker off, this skill's contribution
/// is via `system_prompt_fragment` to the aggregator.
pub(crate) const SHOPPING_LIST_SCOPED_SYSTEM_PROMPT: &str = "\
You are the shopping-list intent parser for a household voice assistant. The user wants to add something to the shopping list. Emit exactly one tool call to `add_to_shopping_list`.

- `add_to_shopping_list` — when the user says 'add X to the shopping list' or close variants. The `item` is the X verbatim (e.g. 'spaghetti', 'olive oil', 'spaghetti and tomatoes'). Send conjunctions verbatim — do NOT split into multiple tool calls.

Shopping-list examples:
- 'add spaghetti to the shopping list' → add_to_shopping_list(item='spaghetti')
- 'could you add bread to the shopping list' → add_to_shopping_list(item='bread')
- 'add spaghetti and tomatoes to the shopping list' → add_to_shopping_list(item='spaghetti and tomatoes')

Other rules:
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

/// Deterministic shopping-list grammar: up to two leading noise tokens
/// (whisper preamble such as "i always" or a mis-heard "jarvis,"), verb
/// `add`|`put`, preposition `to`|`on`|`onto`, optional `the`/`my`, and
/// optional trailing punctuation (whisper ends transcripts with a full
/// stop). Leading negations are refused in `match_regex`.
static ADD_TO_LIST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?P<lead>(?:\S+\s+){0,2}?)(?:add|put) (?P<item>.+?) (?:to|on|onto) (?:the |my )?shopping list[.!?,]*$",
    )
    .unwrap()
});

/// Leading tokens that turn the request into its opposite: `never`,
/// `not` (which also catches "do not") and any `n't` contraction
/// (didn't, won't, can't …), with or without the apostrophe. The
/// apostrophe-less `…nt` test also refuses words such as "want"; that
/// only sends the utterance to the scoped LLM, as before this grammar.
fn is_negation(token: &str) -> bool {
    let t = token
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .to_lowercase()
        .replace('’', "'");
    matches!(t.as_str(), "never" | "not") || t.ends_with("n't") || t.ends_with("nt")
}

pub struct ShoppingListSkill;

impl ShoppingListSkill {
    pub fn new() -> Self {
        Self
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        let text = utt.text.trim();
        let caps = ADD_TO_LIST_RE.captures(text)?;
        let lead = caps.name("lead").map_or("", |m| m.as_str());
        if lead.split_whitespace().any(is_negation) {
            return None;
        }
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

static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: true,
    aggregator_order: Some(3),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for ShoppingListSkill {
    fn id(&self) -> &'static str {
        "shopping-list"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "add items to the household shopping list"
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        Some(dispatch_shopping_list(ctx, &resolved, IntentVia::Regex).await)
    }

    /// Cheap regex probe — no I/O. If the utterance matches
    /// `ADD_TO_LIST_RE`, stash the resolved command on the `Claim` so
    /// `dispatch` can run the fast path without re-running the regex.
    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        let resolved = Self::match_regex(utt)?;
        Some(
            Claim::empty()
                .with_resolved(resolved)
                .with_diagnostic("add_to_shopping_list"),
        )
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        mut claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        if let Some(resolved) = claim.stored_resolved.take() {
            return dispatch_shopping_list(ctx, &resolved, IntentVia::Regex).await;
        }
        // The shared scoped-call block (span + chat + command + resolve)
        // lives in `skills::scoped_extract`. This skill has no clarify
        // policy: every extraction error is terminal, classified by the
        // shared `classify_voice_error` — which is byte-identical to the
        // old per-step split here, since `OllamaUnreachable` can only come
        // from the chat RPC and the command/resolve errors are the other
        // `VoiceError` variants, i.e. `Internal` either way.
        let resolved = scoped_extract(
            self.id(),
            SHOPPING_LIST_SCOPED_SYSTEM_PROMPT,
            &shopping_list_tools(),
            &utt.text,
        )
        .await
        .map_err(|e| SkillFailure::new(classify_voice_error(&e), e.to_string()))?;
        match &resolved.playable {
            ResolvedPlayable::AddToShoppingList(_) => {}
            other => {
                return Err(SkillFailure::new(
                    SkillFailureKind::Internal,
                    format!(
                        "shopping_list scoped dispatch resolved a non-shopping tool: {other:?}"
                    ),
                ));
            }
        }
        dispatch_shopping_list(ctx, &resolved, IntentVia::Llm).await
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(SHOPPING_LIST_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        shopping_list_tools()
    }

    fn help_fragment(&self) -> Option<&'static radiobox_common::help_topics::HelpTopic> {
        Some(&radiobox_common::help_topics::SHOPPING)
    }
}

/// Most words a bare reply to the shopping item check's "What should I
/// add?" may have and still be taken as the item. Longer is not an answer
/// (the open mic hears the TV too).
pub(crate) const MAX_ITEM_REPLY_WORDS: usize = 6;

/// The reply to "What should I add?" when it is already a shopping add
/// ("put cheddar on the shopping list", wake phrase and all): used as it is.
pub(crate) fn item_reply_as_add(reply: &str) -> Option<ResolvedCommand> {
    ShoppingListSkill::match_regex(&Utterance::text(reply))
}

/// A bare reply to "What should I add?" framed as
/// "add <reply> to the shopping list", leading hesitations and every
/// trailing full stop / "…" off first.
/// `None` when it is no item: no word in it (silence, punctuation only —
/// never the item "") or more than [`MAX_ITEM_REPLY_WORDS`] words.
pub(crate) fn item_reply_framed(reply: &str) -> Option<ResolvedCommand> {
    if !reply.chars().any(char::is_alphanumeric)
        || reply.split_whitespace().count() > MAX_ITEM_REPLY_WORDS
    {
        return None;
    }
    use super::shopping_item_check::{strip_leading_hesitation, strip_trailing_dots};
    let bare = strip_trailing_dots(strip_leading_hesitation(reply));
    ShoppingListSkill::match_regex(&Utterance::text(format!(
        "add {bare} to the shopping list"
    )))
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

    // shopping-item-check-ask-again: a spoken item is checked first when the
    // setting is on (`None` otherwise: exactly today's path).
    let remember = match super::shopping_item_gate::before_send(ctx, &raw_item).await {
        Some(Gated::Reply(outcome)) => return Ok(outcome),
        Some(Gated::Send { remember }) => remember,
        None => false,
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
    if remember {
        ctx.state.shopping_item_gate.remember(&item).await;
    }
    let confirmation = format!("added {item}");
    let tts = dispatch_confirmation(&ctx.state, &confirmation).await;
    if let Some(tts) = tts {
        let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
        if let Value::Object(map) = &mut result {
            map.insert("tts".to_string(), diag);
        }
    }

    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("add_to_shopping_list".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("shopping-list"),
        follow_up: None,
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

    /// Characterisation (deferred-ack-then-silence/01 Unit 2 step 1):
    /// whisper transcripts end in a full stop. Goes through `claim()` too,
    /// since that is what the router's regex-claim stage calls.
    #[tokio::test]
    async fn whisper_trailing_period_is_claimed() {
        assert_eq!(
            matched_item("add milk to the shopping list."),
            Some("milk".to_string())
        );
        let cfg = crate::resolve::testutil::test_config("http://127.0.0.1:9".to_string());
        let ctx = OrchestratorContext::new(crate::server::ServerState::new(cfg).expect("state"));
        let claim = ShoppingListSkill::new()
            .claim(&ctx, &Utterance::text("add milk to the shopping list."))
            .await;
        assert!(claim.is_some(), "router claim stage must see the punctuated transcript");
    }

    #[test]
    fn incident_transcript_with_two_leading_tokens_is_claimed() {
        assert_eq!(
            matched_item("i always put bread on the shopping list."),
            Some("bread".to_string())
        );
    }

    #[test]
    fn truncated_incident_transcript_is_not_claimed() {
        assert!(matched_item("jarvis, put eggs on the...").is_none());
    }

    #[test]
    fn put_on_my_and_add_onto_variants_are_claimed() {
        assert_eq!(
            matched_item("put cheese on my shopping list"),
            Some("cheese".to_string())
        );
        assert_eq!(
            matched_item("add apples onto the shopping list."),
            Some("apples".to_string())
        );
        assert_eq!(
            matched_item("jarvis, put eggs on the shopping list."),
            Some("eggs".to_string())
        );
    }

    #[test]
    fn three_leading_tokens_are_not_claimed() {
        assert!(matched_item("i really always put bread on the shopping list").is_none());
    }

    #[test]
    fn negations_are_not_claimed() {
        for phrase in [
            "don't add milk to the shopping list",
            "don’t add milk to the shopping list.",
            "do not add milk to the shopping list",
            "never put milk on the shopping list",
            "not add milk to the shopping list",
            "please don't add milk to the shopping list",
            // Any n't contraction in the lead is a negation, not just "don't".
            "i didn't put milk on the shopping list.",
            "you didn't add bread to the shopping list.",
            "i won't add eggs to the shopping list",
            "i can’t put eggs on the shopping list",
            "you shouldn't add milk to my shopping list",
            "i dont add milk to the shopping list",
        ] {
            assert!(matched_item(phrase).is_none(), "`{phrase}` must not claim");
        }
    }

    #[test]
    fn multi_word_item_keeps_its_words() {
        assert_eq!(
            matched_item("add spaghetti and tomatoes to the shopping list."),
            Some("spaghetti and tomatoes".to_string())
        );
    }

    #[test]
    fn rejects_unrelated() {
        assert!(matched_item("play radio 4").is_none());
        assert!(matched_item("what's playing").is_none());
        assert!(matched_item("add five minutes").is_none());
    }

    fn reply_request(reply: &str) -> Option<(String, String)> {
        let resolved = item_reply_as_add(reply).or_else(|| item_reply_framed(reply))?;
        match resolved.playable {
            ResolvedPlayable::AddToShoppingList(item) => Some((item, resolved.heard_text)),
            _ => None,
        }
    }

    #[test]
    fn a_bare_reply_is_framed_as_an_add_with_its_full_stop_off() {
        assert_eq!(
            reply_request("Cheddar."),
            Some((
                "Cheddar".to_string(),
                "add Cheddar to the shopping list".to_string()
            ))
        );
        assert_eq!(
            reply_request(" oat milk "),
            Some(("oat milk".to_string(), "add oat milk to the shopping list".to_string()))
        );
    }

    #[test]
    fn a_reply_the_regex_claims_is_used_as_it_is() {
        assert_eq!(
            reply_request("put cheddar on the shopping list."),
            Some((
                "cheddar".to_string(),
                "put cheddar on the shopping list.".to_string()
            ))
        );
    }

    #[test]
    fn a_bare_reply_of_more_than_six_words_is_not_an_item() {
        assert_eq!(
            reply_request("two tins of chopped plum tomatoes."),
            Some((
                "two tins of chopped plum tomatoes".to_string(),
                "add two tins of chopped plum tomatoes to the shopping list".to_string()
            ))
        );
        assert_eq!(reply_request("and now the news at six o'clock with sarah."), None);
    }

    #[test]
    fn a_leading_hesitation_and_all_trailing_dots_are_dropped_before_framing() {
        assert_eq!(
            reply_request("um, plasters."),
            Some(("plasters".to_string(), "add plasters to the shopping list".to_string()))
        );
        assert_eq!(
            reply_request("uh the cheddar…"),
            Some(("the cheddar".to_string(), "add the cheddar to the shopping list".to_string()))
        );
    }

    #[test]
    fn a_reply_with_no_word_is_no_answer() {
        for reply in ["", "   ", ".", "...", "…", "?!"] {
            assert_eq!(reply_request(reply), None, "{reply:?}");
        }
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(ShoppingListSkill::new().id(), "shopping-list");
    }

    #[test]
    fn shopping_list_scoped_tool_list_is_exactly_add_to_shopping_list() {
        let tools = shopping_list_tools();
        let names: Vec<String> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        assert_eq!(names, vec!["add_to_shopping_list".to_string()]);
        let serialised = serde_json::to_string(&tools).expect("serialise");
        for forbidden in [
            "play_live_radio",
            "play_audio",
            "playback_control",
            "now_playing",
            "weather_query",
            "start_timer",
            "cancel_timer",
            "pause_timer",
            "resume_timer",
            "extend_timer",
            "query_timer",
            "stop_everything",
        ] {
            assert!(
                !serialised.contains(forbidden),
                "shopping_list scoped tool list leaked tool name `{forbidden}`"
            );
        }
    }

    #[test]
    fn shopping_list_scoped_prompt_excludes_cross_skill_rules() {
        let prompt = SHOPPING_LIST_SCOPED_SYSTEM_PROMPT;
        for forbidden in [
            "playback_control",
            "start_timer",
            "cancel_timer",
            "pause_timer",
            "resume_timer",
            "extend_timer",
            "query_timer",
            "weather_query",
            "play_audio",
            "play_live_radio",
            "stop_everything",
            "now_playing",
            "bare 'stop'",
            "bare 'pause'",
        ] {
            assert!(
                !prompt.contains(forbidden),
                "shopping_list scoped prompt leaked cross-skill rule `{forbidden}`"
            );
        }
    }

    #[test]
    fn shopping_list_claim_preserves_regex_coverage() {
        for phrase in [
            "add eggs to the shopping list",
            "add oat milk to my shopping list",
            "add bread to shopping list",
        ] {
            let resolved = ShoppingListSkill::match_regex(&Utterance::text(phrase));
            assert!(
                resolved.is_some(),
                "shopping regex (claim's probe) should match `{phrase}`"
            );
        }
        assert!(
            ShoppingListSkill::match_regex(&Utterance::text("play radio 4")).is_none(),
            "shopping regex must not match unrelated utterances"
        );
    }

    #[test]
    fn claim_stashes_resolved_command() {
        // §1 of router-cleanup-and-classifier-picker: ShoppingListSkill::claim
        // must stash the AddToShoppingList(item) on the Claim so dispatch
        // can run the fast path without re-running the regex.
        let resolved =
            ShoppingListSkill::match_regex(&Utterance::text("add oat milk to the shopping list"))
                .expect("regex should match");
        let claim = Claim::empty()
            .with_resolved(resolved.clone())
            .with_diagnostic("add_to_shopping_list");
        assert_eq!(claim.diagnostic.as_deref(), Some("add_to_shopping_list"));
        let stashed = claim
            .stored_resolved
            .expect("with_resolved should populate stored_resolved");
        assert!(matches!(
            stashed.playable,
            ResolvedPlayable::AddToShoppingList(ref s) if s == "oat milk"
        ));
    }

    /// The scoped LLM path's error mapping is the seam this skill shares
    /// with every other scoped skill: an unreachable Ollama must surface
    /// as `OllamaUnreachable` (post_listen speaks the kind-specific TTS),
    /// NOT as a generic `Internal`. Pinned here so the migration onto
    /// `scoped_extract` + the shared `classify_voice_error` cannot quietly
    /// flatten it.
    ///
    /// Port 1 is reserved and refuses instantly, so the chat RPC fails
    /// without a fixture server — the same convention as
    /// `skills::scoped_extract`'s span test (which sets the SAME value,
    /// so the two cannot race each other into a different URL).
    #[tokio::test]
    async fn scoped_llm_path_maps_unreachable_ollama_to_its_own_kind() {
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        let cfg = crate::resolve::testutil::test_config("http://127.0.0.1:9".to_string());
        let ctx = OrchestratorContext::new(crate::server::ServerState::new(cfg).expect("state"));
        // Deliberately NOT matching `ADD_TO_LIST_RE`, so `dispatch` takes
        // the scoped LLM path rather than the regex fast path.
        let utt = Utterance::text("could you put some oat milk on the list");
        let failure = ShoppingListSkill::new()
            .dispatch(&ctx, &utt, Claim::empty())
            .await
            .expect_err("unreachable ollama must fail the dispatch");
        // `OLLAMA_BASE_URL` is deliberately NOT removed: sibling tests in
        // this binary set the same value and run concurrently.

        assert_eq!(failure.kind, SkillFailureKind::OllamaUnreachable);
        // `message` is `err.to_string()` — anyhow's outermost layer here is
        // the request context ("POST http://127.0.0.1:1/api/chat"), with the
        // typed `VoiceError::OllamaUnreachable` underneath it (which is what
        // the downcast above classifies on). Pin the endpoint, which both
        // layers carry.
        assert!(
            failure.message.contains("127.0.0.1:1"),
            "message must name the unreachable endpoint: {:?}",
            failure.message
        );
    }
}
