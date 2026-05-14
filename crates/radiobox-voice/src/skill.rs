//! `Skill` trait and protocol types for the orchestrator's intent layer.
//!
//! A `Skill` owns one intent surface — its anchored regexes, its dispatch,
//! and (optionally) its own LLM call. A `SkillRouter` (defined in the
//! orchestrator crate) walks a `Vec<Box<dyn Skill<_>>>` in registration
//! order, calling `try_dispatch` on each. First `Some` wins; if every
//! skill returns `None`, the router invokes a designated *fallthrough*
//! skill — its `try_dispatch` is contracted to always produce a result
//! (typically by driving the LLM).
//!
//! `try_dispatch` uses `async-trait` so each skill body is one
//! contiguous async block. The opaque `SkillMatch`/`FallthroughMatch`
//! handoff used to live here; collapsing the trait into one method
//! removes that ceremony.
//!
//! `SkillContext` is a marker trait. The concrete type lives in the
//! orchestrator (it carries `Arc<ServerState>` and the handles a skill
//! needs at dispatch time); the trait sits here so this crate doesn't
//! pull in orchestrator internals.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::types::ResolvedCommand;

/// User input the router receives. `audio` is present when the satellite
/// shipped a WAV alongside the (possibly ASR-derived) text.
#[derive(Debug, Clone, Default)]
pub struct Utterance {
    pub text: String,
    pub audio: Option<Vec<u8>>,
}

impl Utterance {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            audio: None,
        }
    }

    pub fn with_audio(text: impl Into<String>, audio: Vec<u8>) -> Self {
        Self {
            text: text.into(),
            audio: Some(audio),
        }
    }
}

/// How a skill produced its command. Mirrors the `intent.via` field in
/// the activations buffer spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IntentVia {
    Regex,
    Llm,
    None,
}

impl IntentVia {
    pub fn as_str(self) -> &'static str {
        match self {
            IntentVia::Regex => "regex",
            IntentVia::Llm => "llm",
            IntentVia::None => "none",
        }
    }
}

/// Confirmation hint a skill emits alongside its result. The router runs
/// the canned-WAV-via-satellite vs Piper-TTS decision on this; skills
/// don't speak directly.
#[derive(Debug, Clone)]
pub struct Confirmation {
    pub text: String,
    pub canned_id_hint: Option<&'static str>,
}

impl Confirmation {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            canned_id_hint: None,
        }
    }

    pub fn with_canned(text: impl Into<String>, canned_id: &'static str) -> Self {
        Self {
            text: text.into(),
            canned_id_hint: Some(canned_id),
        }
    }
}

/// What a skill returns from `try_dispatch` on a successful claim. The
/// router uses `result` to build the HTTP envelope, `confirmation` to
/// drive the confirmation dispatcher, and `via` + `activation_args` to
/// populate the activations buffer record.
#[derive(Debug)]
pub struct SkillOutcome {
    pub via: IntentVia,
    /// The tool name written to `intent.command` in activation records.
    /// Skills produce a kebab-case or snake_case tool id matching what
    /// the legacy MCP tool surface used (e.g. `"play_live_radio"`,
    /// `"start_timer"`, `"silence_chime"`).
    pub tool: Option<String>,
    /// The HTTP envelope payload that goes into the response body's
    /// `command`/`args` section. Shape is per-skill.
    pub result: Value,
    /// `None` means "speak nothing" (e.g. now-playing with no track).
    pub confirmation: Option<Confirmation>,
    /// What gets serialised into `intent.args` in the activation record.
    pub activation_args: Value,
    /// Whether the caller should run the implicit-unpause hook after this
    /// dispatch. True for commands that didn't directly touch playback
    /// (timer ops, now-playing, search, post-action arms). False for
    /// commands that own the playback state themselves.
    pub should_unpause_after: bool,
    /// Override for the skill id reported in spans and the activations
    /// buffer's `intent.skill` field. `None` → the router uses the
    /// dispatching skill's `id()`. Set this in per-variant `dispatch_*`
    /// handlers so the activation record reflects the **functional**
    /// skill (e.g. `"weather"`, `"timer"`, `"bbc"`) rather than the
    /// routing mechanism (`"llm_fallthrough"`).
    pub attributed_skill: Option<&'static str>,
}

impl SkillOutcome {
    pub fn no_match() -> Self {
        Self {
            via: IntentVia::None,
            tool: None,
            result: Value::Null,
            confirmation: None,
            activation_args: Value::Null,
            should_unpause_after: false,
            attributed_skill: None,
        }
    }
}

/// Marker trait for whatever orchestrator state a skill needs at dispatch
/// time. The concrete type (carrying `Arc<ServerState>` and resolver
/// handles) lives in the orchestrator crate.
pub trait SkillContext: Send + Sync {}

/// What a skill returns when dispatch fails. Mirrors the orchestrator's
/// `AppError` enum shape — variant + tool + message — without pulling
/// orchestrator-specific types into this crate. The orchestrator
/// translates `SkillFailure → AppError → Response` at the
/// post_listen / post_say boundary.
#[derive(Debug, Clone)]
pub struct SkillFailure {
    pub kind: SkillFailureKind,
    pub tool: Option<String>,
    pub message: String,
    /// Whether the orchestrator should speak an error TTS phrase. Skills
    /// silence this for paths where speaking would be wrong (e.g. a
    /// failed `stop` shouldn't announce its failure).
    pub speak_error_on_failure: bool,
    /// Confirmation TTS diagnostic captured by the skill before the
    /// failure occurred — e.g. when `dispatch_live_station` joins an
    /// optimistic confirmation TTS with the resolver call and the
    /// resolver fails after the confirmation has already spoken. Carried
    /// as a serialized [`crate::tts::TtsDiagnostic`] so the type stays in
    /// the orchestrator crate.
    pub confirmation_tts: Option<Value>,
    /// Error TTS diagnostic when the skill spoke the error itself
    /// (typically paired with `speak_error_on_failure = false` to stop
    /// the orchestrator from double-speaking). Serialized form of the
    /// orchestrator's `TtsDiagnostic`.
    pub existing_error_tts: Option<Value>,
}

impl SkillFailure {
    pub fn new(kind: SkillFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            tool: None,
            message: message.into(),
            speak_error_on_failure: true,
            confirmation_tts: None,
            existing_error_tts: None,
        }
    }

    pub fn with_tool(mut self, tool: impl Into<String>) -> Self {
        self.tool = Some(tool.into());
        self
    }

    pub fn silent(mut self) -> Self {
        self.speak_error_on_failure = false;
        self
    }

    pub fn with_confirmation_tts(mut self, diag: Value) -> Self {
        self.confirmation_tts = Some(diag);
        self
    }

    pub fn with_existing_error_tts(mut self, diag: Value) -> Self {
        self.existing_error_tts = Some(diag);
        self
    }
}

/// Error kinds skills can produce. One-to-one with `AppError` in the
/// orchestrator so the translation is mechanical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillFailureKind {
    Validation,
    UnknownEntity,
    ResolverUnreachable,
    OllamaUnreachable,
    ResolveFailed,
    PlaybackFailed,
    Internal,
    WhatsAppUnreachable,
    WhatsAppSendFailed,
}

/// What a skill returns from `claim` when it wants the turn. The router
/// hands the `Claim` back to the skill's `dispatch` so the skill can
/// produce the outcome.
///
/// Two cache fields, used by different `claim` shapes:
/// - `stored_result` carries an already-executed `SkillOutcome` (used by
///   the default `claim` impl that wraps `try_dispatch`). `dispatch`
///   returns it verbatim.
/// - `stored_resolved` carries a pre-resolved `ResolvedCommand` produced
///   by a custom `claim`'s cheap probe (regex, lookup). `dispatch`
///   consumes it and runs the matching dispatch arm without re-running
///   the resolution work.
///
/// Both default to `None`; skills set whichever fits their probe shape.
#[derive(Debug)]
pub struct Claim {
    /// Optional diagnostic payload (e.g. matched keyword) for logs.
    pub diagnostic: Option<String>,
    /// Stored result from the default-impl path. `dispatch`'s default
    /// impl consumes this; custom `dispatch` implementations ignore it.
    pub stored_result: Option<Result<SkillOutcome, SkillFailure>>,
    /// Pre-resolved command stashed by a custom `claim` probe. Migrated
    /// skills (BBC, Timer, ShoppingList) populate this on regex match so
    /// `dispatch` can run the cached arm without re-running the regex.
    pub stored_resolved: Option<ResolvedCommand>,
}

impl Claim {
    /// A custom-`claim` skill builds an empty `Claim` to signal "this is
    /// mine — call my `dispatch`."
    pub fn empty() -> Self {
        Self {
            diagnostic: None,
            stored_result: None,
            stored_resolved: None,
        }
    }

    /// Builder that stashes a resolved command on the claim. `dispatch`
    /// pulls it out via `claim.stored_resolved.take()`.
    pub fn with_resolved(mut self, resolved: ResolvedCommand) -> Self {
        self.stored_resolved = Some(resolved);
        self
    }

    pub fn with_diagnostic(mut self, diag: impl Into<String>) -> Self {
        self.diagnostic = Some(diag.into());
        self
    }
}

/// One intent surface. `try_dispatch` is the legacy single-method seam;
/// `claim` + `dispatch` is the two-phase seam introduced by the
/// skill-claim-router-weather-spike change. Default impls preserve
/// behaviour so unmigrated skills can ignore the new methods.
///
/// `system_prompt_fragment` and `tool_subset` let each LLM-using skill
/// own the slice of the intent prompt and the slice of the tool schema
/// that drive its tool. The `LlmFallthroughSkill` aggregator
/// concatenates fragments in registration order and unions tool subsets
/// at construction time, then passes both to `ollama::chat`. Skills
/// without an LLM surface (pure-regex skills) keep the no-op defaults.
#[async_trait]
pub trait Skill<Ctx: SkillContext>: Send + Sync {
    /// Kebab-case id written to `intent.skill` in activation records.
    fn id(&self) -> &'static str;

    /// One-line description shown to the skill-picker LLM. Defaults to
    /// `id()` so unmigrated skills work; migrated skills override with a
    /// human-readable hint.
    fn description(&self) -> &'static str {
        self.id()
    }

    /// Claim or pass. On `Some(Ok(_))` the router records this skill's
    /// id and returns the outcome; on `Some(Err(_))` the router records
    /// the failure for HTTP error mapping. `None` lets the next skill
    /// try.
    async fn try_dispatch(
        &self,
        ctx: &Ctx,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>>;

    /// Cheap "is this mine?" probe. Per the `skill-routing` capability:
    /// MUST NOT call an LLM, MUST NOT perform network I/O, MUST be
    /// deterministic. The default impl wraps `try_dispatch` and caches
    /// its result so unmigrated skills behave identically; migrated
    /// skills override this with a real cheap probe and leave `dispatch`
    /// to produce the outcome.
    async fn claim(&self, ctx: &Ctx, utt: &Utterance) -> Option<Claim> {
        let res = self.try_dispatch(ctx, utt).await?;
        Some(Claim {
            diagnostic: None,
            stored_result: Some(res),
            stored_resolved: None,
        })
    }

    /// Commit to handling. Default impl returns the result cached by the
    /// default `claim` impl. Migrated skills override `dispatch` to do
    /// the work (and may issue scoped LLM calls); the `Claim` carries
    /// any payload the skill stashed during `claim`.
    async fn dispatch(
        &self,
        ctx: &Ctx,
        utt: &Utterance,
        mut claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        if let Some(res) = claim.stored_result.take() {
            return res;
        }
        match self.try_dispatch(ctx, utt).await {
            Some(res) => res,
            None => Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!(
                    "skill {} claimed but dispatch produced no result",
                    self.id()
                ),
            )),
        }
    }

    /// Per-skill system-prompt fragment contributed to the LLM aggregator.
    /// `None` means "this skill does not participate in the LLM prompt".
    fn system_prompt_fragment(&self) -> Option<&'static str> {
        None
    }

    /// Per-skill tool schemas contributed to the LLM aggregator.
    /// Empty means "this skill does not contribute any tools".
    fn tool_subset(&self) -> Vec<Value> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intent_via_serialises_lowercase() {
        assert_eq!(serde_json::to_string(&IntentVia::Regex).unwrap(), "\"regex\"");
        assert_eq!(serde_json::to_string(&IntentVia::Llm).unwrap(), "\"llm\"");
        assert_eq!(serde_json::to_string(&IntentVia::None).unwrap(), "\"none\"");
    }

    #[test]
    fn utterance_with_audio_carries_both_text_and_bytes() {
        let utt = Utterance::with_audio("hi", vec![1, 2, 3]);
        assert_eq!(utt.text, "hi");
        assert_eq!(utt.audio.as_deref(), Some(&[1u8, 2, 3][..]));
    }

    #[test]
    fn skill_failure_silent_clears_speak_flag() {
        let f = SkillFailure::new(SkillFailureKind::Internal, "x").silent();
        assert!(!f.speak_error_on_failure);
    }
}
