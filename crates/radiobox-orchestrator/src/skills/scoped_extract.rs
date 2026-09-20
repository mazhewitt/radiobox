//! The scoped-skill LLM extraction call, shared.
//!
//! A scoped skill that cannot answer from its own regexes asks the intent
//! model with ITS OWN system prompt and ITS OWN tool subset, then turns the
//! tool call into a [`ResolvedCommand`]. That block —
//! `Input::text` → [`VoiceConfig::for_intent`] → `voice.intent` span →
//! [`ollama::chat`] → `tool_call_to_command` → `resolve` — was copied into
//! every scoped skill. It lives here once (design D7 of
//! `bbc-episode-stepping`); `bbc.rs`, `shopping_list.rs`, `weather/mod.rs`,
//! `timer.rs`, `maths/skill.rs` and `spotify/mod.rs` are migrated so far
//! (spotify via the raw-tool-call entry point below), the other scoped
//! skills still carry their copies.
//!
//! `llm_fallthrough.rs` is deliberately NOT a caller: it is the aggregator,
//! not a scoped skill, and its `voice.intent` span ends on the FULL
//! chat→command→resolve result (so an unresolvable entity makes the span
//! `ok=false`), where this helper ends on the chat RPC alone. See the
//! note on `resolve_via_llm` there.
//!
//! What stays with the caller is POLICY: whether an extraction error is
//! recoverable by re-speaking (clarify window) or terminal. This helper is
//! deliberately error-transparent — it returns the typed `VoiceError` (via
//! `anyhow`) from whichever of the three steps failed.

use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::skill::SkillFailureKind;
use radiobox_voice::{ollama, tools, Input, ResolvedCommand, VoiceConfig, VoiceError};
use serde_json::Value;
use uuid::Uuid;

/// Run one scoped-skill extraction: chat with `system_prompt` + `tools` over
/// `text`, then command → resolve.
///
/// `think: false` — a scoped skill does entity extraction, not
/// disambiguation (`tighten-voice-turn-latency-budget` D2).
///
/// The `voice.intent` span (`scope=scoped`, `skill`, `model`) measures the
/// LLM RPC ONLY: it ends on the chat result, NOT after the local
/// command/resolve steps, which is the span semantics the
/// latency-observability spec pins ("scoped-skill LLM call").
pub(crate) async fn scoped_extract(
    skill_id: &'static str,
    system_prompt: &str,
    tools: &[Value],
    text: &str,
) -> anyhow::Result<ResolvedCommand> {
    let (resolved, _salvaged) =
        scoped_extract_inner(skill_id, system_prompt, tools, text, |_span, _chat| {}).await?;
    Ok(resolved)
}

/// [`scoped_extract`] for a skill that needs the extraction's PROVENANCE:
/// returns the low-trust `salvaged` flag off the winning `ToolCall`
/// alongside the resolved command, and records it on the `voice.intent`
/// span as `state_change.salvaged` BEFORE the span ends (the nightly turn
/// audit reads that attr; an attr set after the span is emitted would be
/// silently dropped).
///
/// Only `timer.rs` needs this today — `salvaged-state-change-announce-undo`
/// makes an armed `start_timer` speak announce+undo instead of the
/// trusted-path ack. Skills that do not care keep the plain
/// [`scoped_extract`], whose span attrs are unchanged.
pub(crate) async fn scoped_extract_with_salvage(
    skill_id: &'static str,
    system_prompt: &str,
    tools: &[Value],
    text: &str,
) -> anyhow::Result<(ResolvedCommand, bool)> {
    scoped_extract_inner(skill_id, system_prompt, tools, text, |span, chat_result| {
        let salvaged = chat_result.as_ref().map(|tc| tc.salvaged).unwrap_or(false);
        span.set_attr("state_change.salvaged", salvaged);
    })
    .await
}

/// The shared body of both entry points. `decorate` runs on the still-open
/// span with the chat result in hand, so a caller can record a
/// provenance attr before `end` emits the span.
async fn scoped_extract_inner(
    skill_id: &'static str,
    system_prompt: &str,
    tools: &[Value],
    text: &str,
    decorate: impl FnOnce(&mut SpanGuard, &anyhow::Result<tools::ToolCall>),
) -> anyhow::Result<(ResolvedCommand, bool)> {
    let chat_result = scoped_intent_chat(skill_id, system_prompt, tools, text, decorate).await;
    let salvaged = chat_result.as_ref().map(|tc| tc.salvaged).unwrap_or(false);
    Ok((resolve_from_chat(chat_result)?, salvaged))
}

/// The scoped `voice.intent` LLM RPC itself: config, span, chat, span end.
/// The one copy of the span contract — every entry point in this module
/// goes through it, so `scope`/`skill`/`model` and the end-on-chat-result
/// semantics cannot drift between them.
async fn scoped_intent_chat(
    skill_id: &'static str,
    system_prompt: &str,
    tools: &[Value],
    text: &str,
    decorate: impl FnOnce(&mut SpanGuard, &anyhow::Result<tools::ToolCall>),
) -> anyhow::Result<tools::ToolCall> {
    let input = Input::text(text.to_string());
    let cfg = VoiceConfig::for_intent();
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let mut intent_span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
        .attr("scope", "scoped")
        .attr("skill", skill_id)
        .attr("model", cfg.model.as_str());
    let chat_result = ollama::chat(&input, &cfg, system_prompt, tools, false).await;
    decorate(&mut intent_span, &chat_result);
    intent_span.end(chat_result.is_ok());
    chat_result
}

/// [`scoped_extract`] for a skill that consumes the RAW [`tools::ToolCall`]
/// instead of a [`ResolvedCommand`]: same span, same `VoiceConfig`, same
/// `think: false`, but WITHOUT `tool_call_to_command` / `resolve`.
///
/// Spotify needs this — its dispatch reads the tool call directly
/// (`heard_text` falls back to the utterance when the model omits it, and
/// a non-`play_spotify` tool name is a silent `Internal`), both of which
/// the command/resolve steps would turn into spoken failures.
pub(crate) async fn scoped_extract_tool_call(
    skill_id: &'static str,
    system_prompt: &str,
    tools: &[Value],
    text: &str,
) -> anyhow::Result<tools::ToolCall> {
    scoped_intent_chat(skill_id, system_prompt, tools, text, |_span, _chat| {}).await
}

/// Finish the scoped extraction from an already-awaited chat result:
/// chat → command → resolve. Returns the typed `VoiceError` (via `anyhow`)
/// on failure of ANY step so the caller can decide recoverable-clarify vs
/// terminal-failure. Kept separate from the chat RPC so the `voice.intent`
/// span can be ended on the chat result alone.
fn resolve_from_chat(
    chat_result: anyhow::Result<tools::ToolCall>,
) -> anyhow::Result<ResolvedCommand> {
    let tool_call = chat_result?;
    let command = tools::tool_call_to_command(&tool_call)?;
    let resolved = radiobox_voice::resolve::resolve(command)?;
    Ok(resolved)
}

/// Map an extraction error onto the terminal-failure kind every scoped
/// skill uses: an unreachable intent model is its own kind (post_listen
/// speaks a kind-specific phrase), everything else is `Internal`.
///
/// Applying this to ALL THREE steps of [`scoped_extract`] is equivalent to
/// the per-step split the skills used to write by hand:
/// `VoiceError::OllamaUnreachable` is constructed in exactly one place
/// (`radiobox_voice::ollama`), so it can only ever come from the chat RPC;
/// the `tool_call_to_command` / `resolve` errors are the other
/// `VoiceError` variants (`NoToolCall`, `UnknownTool`, `MissingArgument`,
/// `BadArgument`, `UnresolvedEntity`), which land on `Internal` either way.
///
/// A skill with a RICHER policy (lights' `UnresolvedEntity` refusal, bbc's
/// clarify-on-failure) keeps its own classifier — that divergence is the
/// signal, not the boilerplate.
pub(crate) fn classify_voice_error(err: &anyhow::Error) -> SkillFailureKind {
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        match voice_error {
            VoiceError::OllamaUnreachable { .. } => SkillFailureKind::OllamaUnreachable,
            _ => SkillFailureKind::Internal,
        }
    } else {
        SkillFailureKind::Internal
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_common::span::{test_capture_start, test_capture_take};

    /// The span attributes are the seam other code reads (dashboards, the
    /// `voice_intent_spans` integration test). Pin them here on the failure
    /// path — an unreachable Ollama still emits the span, with `ok=false`.
    #[tokio::test]
    async fn emits_voice_intent_span_with_scope_skill_and_model() {
        // Port 1 is reserved and refuses instantly: the chat RPC fails
        // without a fixture server, which is all this test needs.
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        test_capture_start();
        let result = scoped_extract("bbc", "system", &[], "play radio 4").await;
        let lines = test_capture_take();
        // Deliberately NOT removed: sibling tests in this binary set the same
        // value and run concurrently; a removal landing mid-chat would send
        // one of them to the real default URL (a live laptop Ollama).

        assert!(result.is_err(), "unreachable ollama must surface the error");
        let span = lines
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["stage"] == "voice.intent")
            .unwrap_or_else(|| panic!("no voice.intent span emitted; lines={lines:?}"));
        assert_eq!(span["attrs"]["scope"], "scoped", "span: {span}");
        assert_eq!(span["attrs"]["skill"], "bbc", "span: {span}");
        assert!(span["attrs"]["model"].is_string(), "span: {span}");
        assert_eq!(
            span["ok"], false,
            "chat failed, so the span is not ok: {span}"
        );
    }

    /// `salvaged-state-change-announce-undo`: the provenance attr must be
    /// on the EMITTED span, i.e. set before `end`. Asserting on the
    /// captured JSON line (what a real log consumer sees) is the only way
    /// to catch a set-after-emit that an in-memory guard would hide.
    #[tokio::test]
    async fn with_salvage_records_state_change_salvaged_on_the_emitted_span() {
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        test_capture_start();
        let result = scoped_extract_with_salvage("timer", "system", &[], "set a timer").await;
        let lines = test_capture_take();
        // Deliberately NOT removed: sibling tests in this binary set the same
        // value and run concurrently; a removal landing mid-chat would send
        // one of them to the real default URL (a live laptop Ollama).

        assert!(result.is_err(), "unreachable ollama must surface the error");
        let span = lines
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["stage"] == "voice.intent")
            .unwrap_or_else(|| panic!("no voice.intent span emitted; lines={lines:?}"));
        assert_eq!(span["attrs"]["skill"], "timer", "span: {span}");
        assert_eq!(
            span["attrs"]["state_change.salvaged"], false,
            "the provenance attr must ride on the emitted span: {span}"
        );
    }

    /// The plain entry point must stay byte-identical: no provenance attr.
    #[tokio::test]
    async fn plain_scoped_extract_does_not_record_the_salvage_attr() {
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        test_capture_start();
        let _ = scoped_extract("bbc", "system", &[], "play radio 4").await;
        let lines = test_capture_take();
        // Deliberately NOT removed: sibling tests in this binary set the same
        // value and run concurrently; a removal landing mid-chat would send
        // one of them to the real default URL (a live laptop Ollama).

        let span = lines
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["stage"] == "voice.intent")
            .unwrap_or_else(|| panic!("no voice.intent span emitted; lines={lines:?}"));
        assert!(
            span["attrs"]["state_change.salvaged"].is_null(),
            "plain scoped_extract must not gain timer's attr: {span}"
        );
    }

    /// The raw-tool-call entry point emits the SAME span as the
    /// command-returning one (it shares `scoped_intent_chat`) and is
    /// error-transparent: the chat failure surfaces unchanged, with no
    /// `tool_call_to_command` / `resolve` step in between.
    #[tokio::test]
    async fn tool_call_entry_point_emits_the_scoped_span_and_is_error_transparent() {
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        test_capture_start();
        let result = scoped_extract_tool_call("spotify", "system", &[], "play some jazz").await;
        let lines = test_capture_take();
        // Deliberately NOT removed: sibling tests in this binary set the same
        // value and run concurrently; a removal landing mid-chat would send
        // one of them to the real default URL (a live laptop Ollama).

        let err = result.expect_err("unreachable ollama must surface the error");
        assert_eq!(
            classify_voice_error(&err),
            SkillFailureKind::OllamaUnreachable,
            "the typed VoiceError must pass through untouched: {err}"
        );
        let span = lines
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["stage"] == "voice.intent")
            .unwrap_or_else(|| panic!("no voice.intent span emitted; lines={lines:?}"));
        assert_eq!(span["attrs"]["scope"], "scoped", "span: {span}");
        assert_eq!(span["attrs"]["skill"], "spotify", "span: {span}");
        assert!(span["attrs"]["model"].is_string(), "span: {span}");
        assert_eq!(
            span["ok"], false,
            "chat failed, so the span is not ok: {span}"
        );
    }

    /// The one mapping that is NOT `Internal`: an unreachable intent model
    /// gets its own kind so post_listen can speak the right phrase.
    #[tokio::test]
    async fn unreachable_ollama_keeps_its_own_kind() {
        // A genuine transport error — `reqwest::Error` has no public
        // constructor, and port 1 refuses instantly.
        let source = reqwest::get("http://127.0.0.1:1")
            .await
            .expect_err("port 1 refuses");
        let err: anyhow::Error = VoiceError::OllamaUnreachable {
            base_url: "http://127.0.0.1:1".to_string(),
            source,
        }
        .into();
        assert_eq!(
            classify_voice_error(&err),
            SkillFailureKind::OllamaUnreachable
        );
    }

    /// Everything else — other `VoiceError` variants and plain anyhow
    /// errors alike — is terminal-internal.
    #[test]
    fn every_other_error_is_internal() {
        let voice: anyhow::Error = VoiceError::NoToolCall {
            reply: "sorry, what?".to_string(),
        }
        .into();
        assert_eq!(classify_voice_error(&voice), SkillFailureKind::Internal);
        let plain = anyhow::anyhow!("not a VoiceError at all");
        assert_eq!(classify_voice_error(&plain), SkillFailureKind::Internal);
    }
}
