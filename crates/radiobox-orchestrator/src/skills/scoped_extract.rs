//! The scoped-skill LLM extraction call, shared.
//!
//! A scoped skill that cannot answer from its own regexes asks the intent
//! model with ITS OWN system prompt and ITS OWN tool subset, then turns the
//! tool call into a [`ResolvedCommand`]. That block —
//! `Input::text` → [`VoiceConfig::for_intent`] → `voice.intent` span →
//! [`ollama::chat`] → `tool_call_to_command` → `resolve` — was copied into
//! every scoped skill. It lives here once (design D7 of
//! `bbc-episode-stepping`); `bbc.rs` and `shopping_list.rs` are migrated
//! so far, the other scoped skills still carry their copies.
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
    let input = Input::text(text.to_string());
    let cfg = VoiceConfig::for_intent();
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let intent_span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
        .attr("scope", "scoped")
        .attr("skill", skill_id)
        .attr("model", cfg.model.as_str());
    let chat_result = ollama::chat(&input, &cfg, system_prompt, tools, false).await;
    intent_span.end(chat_result.is_ok());
    resolve_from_chat(chat_result)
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
        std::env::remove_var("OLLAMA_BASE_URL");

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
