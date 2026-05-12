//! `Skill` trait and protocol types for the orchestrator's intent layer.
//!
//! A `Skill` owns one intent surface — its anchored regexes, its dispatch,
//! and (optionally) its own LLM call. A `SkillRouter` (defined in the
//! orchestrator crate) walks a `Vec<Box<dyn Skill<_>>>` in registration order,
//! calling `try_match` on each. First match wins; if no skill matches, the
//! router invokes a designated *fallthrough* skill with
//! [`SkillMatch::fallthrough`].
//!
//! Trait objects use `Pin<Box<dyn Future>>` (rather than `async fn` in the
//! trait) because dispatch needs to be dyn-safe. The cost is one heap
//! allocation per call, which is irrelevant on a path that calls Ollama.
//!
//! `SkillContext` is a marker trait. The concrete type lives in the
//! orchestrator (it carries `Arc<ServerState>` and the handles a skill needs
//! at dispatch time); the trait sits here so this crate doesn't pull in
//! orchestrator internals.

use std::any::Any;
use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// Opaque payload a skill produces in `try_match` and consumes in `dispatch`.
/// Skills own both ends of the pipe, so downcasting is a local concern.
///
/// The router also constructs a [`SkillMatch::fallthrough`] when no skill's
/// `try_match` returned `Some` — the fallthrough skill recognises this in
/// `dispatch` and runs its default path (typically: drive the LLM).
pub struct SkillMatch {
    payload: Box<dyn Any + Send + Sync>,
}

impl SkillMatch {
    pub fn new<T: Any + Send + Sync>(payload: T) -> Self {
        Self {
            payload: Box::new(payload),
        }
    }

    /// Construct the synthetic match the router passes to the fallthrough
    /// skill when no regex hit. The fallthrough skill's `dispatch` should
    /// `downcast_ref::<FallthroughMatch>()` first to detect this case.
    pub fn fallthrough(utt: Utterance) -> Self {
        Self::new(FallthroughMatch { utterance: utt })
    }

    pub fn downcast<T: Any>(self) -> Result<T, Self> {
        match self.payload.downcast::<T>() {
            Ok(boxed) => Ok(*boxed),
            Err(payload) => Err(Self { payload }),
        }
    }

    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.payload.downcast_ref()
    }

    pub fn is<T: Any>(&self) -> bool {
        self.payload.is::<T>()
    }
}

/// Marker payload for fallthrough dispatch. The fallthrough skill receives
/// this when no other skill matched; it should drive its default path
/// (typically an LLM call) and produce a `SkillOutcome`.
#[derive(Debug, Clone)]
pub struct FallthroughMatch {
    pub utterance: Utterance,
}

/// How a skill produced its command. Mirrors the `intent.via` field in the
/// activations buffer spec.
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

/// Confirmation hint a skill emits alongside its result. The router runs the
/// canned-WAV-via-satellite vs Piper-TTS decision on this; skills don't speak
/// directly.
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

/// What a skill returns from `dispatch`. The router uses `result` to build
/// the HTTP envelope, `confirmation` to drive the confirmation dispatcher,
/// and `via` + `activation_args` to populate the activations buffer record.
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
        }
    }
}

/// Marker trait for whatever orchestrator state a skill needs at dispatch
/// time. The concrete type (carrying `Arc<ServerState>` and resolver handles)
/// lives in the orchestrator crate.
pub trait SkillContext: Send + Sync {}

/// What a skill returns when dispatch fails. Mirrors the orchestrator's
/// `AppError` enum shape — variant + tool + message — without pulling
/// orchestrator-specific types into this crate. The orchestrator translates
/// `SkillFailure → AppError → Response` at the post_listen / post_say
/// boundary.
#[derive(Debug, Clone)]
pub struct SkillFailure {
    pub kind: SkillFailureKind,
    pub tool: Option<String>,
    pub message: String,
    /// Whether the orchestrator should speak an error TTS phrase. Skills
    /// silence this for paths where speaking would be wrong (e.g. a failed
    /// `stop` shouldn't announce its failure).
    pub speak_error_on_failure: bool,
}

impl SkillFailure {
    pub fn new(kind: SkillFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            tool: None,
            message: message.into(),
            speak_error_on_failure: true,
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

/// Boxed-future return type for trait-object dispatch. Dispatch may fail —
/// `SkillFailure` carries enough to build an HTTP error response with the
/// right status, body, and (optional) spoken error TTS.
pub type SkillDispatchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<SkillOutcome, SkillFailure>> + Send + 'a>>;

/// One intent surface — regex routes, an optional LLM call, and the dispatch
/// that runs the side effects.
pub trait Skill<Ctx: SkillContext>: Send + Sync {
    /// Kebab-case id written to `intent.skill` in activation records.
    fn id(&self) -> &'static str;

    /// Cheap synchronous match. Return `Some` to claim the utterance; the
    /// router will then call `dispatch` on this skill.
    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch>;

    /// Run the side effects (resolver call, state mutation, satellite POST)
    /// and return a `SkillOutcome`. The router runs the confirmation
    /// dispatcher on the outcome's `confirmation` after this returns.
    fn dispatch<'a>(&'a self, ctx: &'a Ctx, m: SkillMatch) -> SkillDispatchFuture<'a>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_match_roundtrips_via_downcast() {
        let m = SkillMatch::new(("station".to_string(), 4u32));
        let recovered: (String, u32) = match m.downcast() {
            Ok(v) => v,
            Err(_) => panic!("downcast failed"),
        };
        assert_eq!(recovered, ("station".to_string(), 4));
    }

    #[test]
    fn skill_match_downcast_ref_does_not_consume() {
        let m = SkillMatch::new(42u32);
        assert_eq!(m.downcast_ref::<u32>().copied(), Some(42));
        assert_eq!(m.downcast_ref::<u32>().copied(), Some(42));
    }

    #[test]
    fn fallthrough_match_carries_utterance() {
        let utt = Utterance::text("play radio 4");
        let m = SkillMatch::fallthrough(utt.clone());
        let f = m.downcast_ref::<FallthroughMatch>().expect("fallthrough");
        assert_eq!(f.utterance.text, "play radio 4");
    }

    #[test]
    fn intent_via_serialises_lowercase() {
        assert_eq!(serde_json::to_string(&IntentVia::Regex).unwrap(), "\"regex\"");
        assert_eq!(serde_json::to_string(&IntentVia::Llm).unwrap(), "\"llm\"");
        assert_eq!(serde_json::to_string(&IntentVia::None).unwrap(), "\"none\"");
    }
}
