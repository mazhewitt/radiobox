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

/// User input the router receives. The ASR transcript is the sole input.
#[derive(Debug, Clone, Default)]
pub struct Utterance {
    pub text: String,
}

impl Utterance {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into() }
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
    /// Bare canned-WAV id (no `.wav`) the router should try satellite-side
    /// before Piper. `None` falls back to a text→id lookup on `text`. Owned
    /// (`String`, not `&'static str`) so skills can request per-instance ids
    /// like `"timer-set-10-minutes"`.
    pub canned_id_hint: Option<String>,
}

impl Confirmation {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            canned_id_hint: None,
        }
    }

    pub fn with_canned(text: impl Into<String>, canned_id: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            canned_id_hint: Some(canned_id.into()),
        }
    }
}

/// Kind of clarification a skill leaves outstanding when it opens a
/// follow-up window. Drives the follow-up answer space: a **closed** kind
/// (`WhichStation` / `WhichProgramme` / `PickFrom`) carries `candidates`
/// and admits an `answer{candidate_id}`; an **open** kind (`RepeatThat`,
/// e.g. "what would you like to play?") carries no candidates and admits
/// only a complete command or `unrelated`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClarificationKind {
    /// "Which station?" — closed, candidate-backed.
    WhichStation,
    /// "Which programme?" — closed, candidate-backed.
    WhichProgramme,
    /// "Which of these?" — closed, candidate-backed (generic pick list).
    PickFrom,
    /// "What would you like to play?" — open; no candidate set.
    RepeatThat,
    /// The transcript ended in whisper's truncation marker ("put eggs on
    /// the…"): the window holds the cut-off prefix (`original_query`) and
    /// the next capture is JOINED to it and routed as a normal command —
    /// never through the follow-up decider (it is joined text, not an
    /// answer). No candidates, no spoken prompt (the cue is the boop).
    Continuation,
    /// "I heard '<item>'. What should I add?" — the shopping item check held
    /// a heard item (`original_query`). The reply is the item: it is framed
    /// as a shopping add and routed straight to the shopping skill as the
    /// second attempt — never through the follow-up decider or the picker
    /// (a bare "cheddar" is not a command). No candidates. Its reply never
    /// asks again, so this question is exempt from the one-hop cap.
    ShoppingItem,
}

impl ClarificationKind {
    /// True for the open prompt whose answer space is "any play intent"
    /// (no closed candidate set to select from). `ShoppingItem` is not one:
    /// its answer space is a shopping item, and its reply never reaches the
    /// code that reads this (decider prompt, answer validation, open-prompt
    /// re-entry).
    pub fn is_open(self) -> bool {
        matches!(self, ClarificationKind::RepeatThat)
    }

    /// Stable snake_case label for tracing spans / logs (matches the serde
    /// wire form).
    pub fn as_str(self) -> &'static str {
        match self {
            ClarificationKind::WhichStation => "which_station",
            ClarificationKind::WhichProgramme => "which_programme",
            ClarificationKind::PickFrom => "pick_from",
            ClarificationKind::RepeatThat => "repeat_that",
            ClarificationKind::Continuation => "continuation",
            ClarificationKind::ShoppingItem => "shopping_item",
        }
    }
}

/// One resolved option a follow-up reply may be matched against. `id` is
/// the stable handle the decider selects (`answer{candidate_id}`); `label`
/// is the human-readable form (e.g. "Radio 4").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub label: String,
}

/// What a class-1 dismissal ("no", "nothing", …) does for this window.
/// Absent (`None`) ⇒ today's behaviour: the dismissal closes the window
/// with a brief acknowledgement and runs nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DismissFallback {
    /// Re-enter the originating skill with this candidate (the same path as
    /// an accepted answer), e.g. "no" to "find one you haven't heard?" →
    /// play the latest episode.
    RunCandidate { candidate: Candidate },
}

/// The outstanding question a follow-up window is opened around. Produced
/// by a skill (which fills its own `skill` id and starts `rounds_used` at
/// 0) and stored verbatim by the orchestrator's `Conversation` as its
/// `pending` payload; `pending == Some(_)` ⇔ the conversation is awaiting
/// a follow-up.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Clarification {
    /// Originating skill id (the dispatching skill's `id()`). Used to
    /// re-enter the right skill on an in-context answer and as the
    /// last-turn-skill prior in Change 3.
    pub skill: String,
    /// What kind of question is outstanding — drives the answer space.
    pub kind: ClarificationKind,
    /// Resolved options to match the reply against. Empty for an open
    /// (`RepeatThat`) prompt.
    pub candidates: Vec<Candidate>,
    /// The query that failed (e.g. "the archers omnibus").
    pub original_query: String,
    /// The prompt that was spoken to the user.
    pub prompt_spoken: String,
    /// Follow-up rounds already consumed in this conversation. The first
    /// cut caps at 1 (one-hop); a resolved follow-up bumps this.
    pub rounds_used: u8,
    /// What a class-1 dismissal does for THIS window. `None` (and absent
    /// from the wire form) ⇒ unchanged dismissal behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_dismiss: Option<DismissFallback>,
}

/// A skill's request to open a no-wake follow-up window for this turn:
/// how long to keep the window open plus the outstanding `clarification`.
/// `SkillOutcome::follow_up == Some(_)` is the per-skill opt-in; absent,
/// behaviour is unchanged (back to wake-listening).
#[derive(Debug, Clone)]
pub struct FollowUp {
    /// How long the no-wake window stays open, in milliseconds.
    pub window_ms: u64,
    /// The question being asked.
    pub clarification: Clarification,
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
    /// Reply prose the skill has ALREADY handled for the kitchen itself
    /// (spoken via its own `dispatch_confirmation`, or deliberately left
    /// unspoken on a text channel) while returning `confirmation: None`.
    /// Text fan-outs (WhatsApp) send it as the reply; nothing dispatches it
    /// to TTS again. `None` for every skill that uses `confirmation`.
    pub reply_text: Option<String>,
    /// What gets serialised into `intent.args` in the activation record.
    pub activation_args: Value,
    /// Override for the skill id reported in spans and the activations
    /// buffer's `intent.skill` field. `None` → the router uses the
    /// dispatching skill's `id()`. Set this in per-variant `dispatch_*`
    /// handlers so the activation record reflects the **functional**
    /// skill (e.g. `"weather"`, `"timer"`, `"bbc"`) rather than the
    /// routing mechanism (`"llm_fallthrough"`).
    pub attributed_skill: Option<&'static str>,
    /// Opt-in: open a no-wake follow-up window for this turn. `None`
    /// (the default for every existing skill) preserves today's behaviour
    /// — the system returns to wake-listening. `Some(_)` asks the router
    /// to speak the prompt and arm the window.
    ///
    /// MUTUAL EXCLUSION: when this is `Some`, `confirmation` MUST be `None`.
    /// The router speaks `follow_up.clarification.prompt_spoken` as the
    /// turn's utterance and IGNORES `confirmation` (it would otherwise be
    /// silently dropped). The `/listen` handler `debug_assert!`s this.
    pub follow_up: Option<FollowUp>,
}

impl SkillOutcome {
    pub fn no_match() -> Self {
        Self {
            via: IntentVia::None,
            tool: None,
            result: Value::Null,
            confirmation: None,
            reply_text: None,
            activation_args: Value::Null,
            attributed_skill: None,
            follow_up: None,
        }
    }
}

/// Marker trait for whatever orchestrator state a skill needs at dispatch
/// time. The concrete type (carrying `Arc<ServerState>` and resolver
/// handles) lives in the orchestrator crate.
pub trait SkillContext: Send + Sync {}

/// Per-skill routing declaration consumed by the orchestrator's
/// `SkillRegistry`. Each `Skill` impl returns a `&'static SkillManifest`
/// declaring its three routing properties plus the ids it must precede in
/// claim-phase iteration.
///
/// The registry derives three operational views from the set of manifests:
/// - the claim-phase dispatch list (topo-sorted by `before`),
/// - the picker advertised set (the ids the picker LLM is allowed to return),
/// - the aggregator skill set in `aggregator_order`.
///
/// See `openspec/specs/skill-routing/spec.md` for the structural invariants
/// the registry enforces over these fields (notably the aggregator-safety-net
/// rule: `picker_advertised && aggregator_order.is_none()` is forbidden).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillManifest {
    /// True iff the skill's `claim` is a cheap regex/keyword probe that
    /// may return `Some` before any LLM call.
    ///
    /// **Currently declarative only** — the registry and router do not
    /// branch on this field at runtime. It exists so a skill's claim
    /// strategy is readable at a glance and so future work can enforce
    /// the `skill-routing` spec's "claim MUST NOT call an LLM" rule
    /// structurally (today the rule is convention).
    pub claims_via_regex: bool,
    /// True iff the picker LLM should be offered this skill's id.
    pub picker_advertised: bool,
    /// `Some(n)` to include the skill's `system_prompt_fragment` and
    /// `tool_subset` in the aggregator's union at position `n`; `None`
    /// excludes it. A picker-advertised skill with `aggregator_order:
    /// None` is rejected at registry construction.
    pub aggregator_order: Option<u32>,
    /// Skill ids this skill MUST precede in the claim-phase dispatch list.
    /// Used by the registry's stable topo sort.
    pub before: &'static [&'static str],
}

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
    /// `WhatsAppUnreachable` while the host says the bridge is logged out
    /// (unpaired sentinel present) — keeps the re-pair reply across the
    /// skill round-trip.
    WhatsAppUnpaired,
    /// `WhatsAppUnreachable` while the bridge reports `reason=client_outdated`
    /// (whatsapp-bridge-stability/06) — keeps the software-update reply
    /// across the skill round-trip.
    WhatsAppOutdated,
    WhatsAppSendFailed,
    /// Spotify Web API client is degraded (refresh token missing/invalid).
    SpotifyUnauthorised,
    /// Spotify Web API transport failure, timeout, or non-play 5xx.
    SpotifyUnreachable,
    /// The Spotify play call (`PUT /v1/me/player/play`) returned 5xx, or
    /// another non-401 rejection of the play request.
    SpotifyPlayFailed,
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
    /// Set by a custom `claim` whose skill's `dispatch` of this claim is
    /// fully deterministic (no model call) although it stashes nothing (it
    /// re-parses the utterance). A claim with a stored command or result is
    /// model-free by construction; an unflagged empty claim (a bare keyword
    /// match) may go on to a model.
    pub model_free: bool,
}

impl Claim {
    /// A custom-`claim` skill builds an empty `Claim` to signal "this is
    /// mine — call my `dispatch`."
    pub fn empty() -> Self {
        Self {
            diagnostic: None,
            stored_result: None,
            stored_resolved: None,
            model_free: false,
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

    /// Mark an empty claim whose dispatch needs no model (see `model_free`).
    pub fn model_free(mut self) -> Self {
        self.model_free = true;
        self
    }

    /// Whether dispatching this claim is fully resolved without a model: it
    /// carries a stored command or result, or its skill marked it
    /// [`Self::model_free`].
    pub fn resolved_without_model(&self) -> bool {
        self.stored_resolved.is_some() || self.stored_result.is_some() || self.model_free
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

    /// Routing declaration consumed by the orchestrator's `SkillRegistry`.
    /// REQUIRED — no default impl, so omitting it is a compile error. The
    /// registry derives the claim-phase dispatch list, the picker advertised
    /// set, and the aggregator skill set from these manifests.
    fn manifest(&self) -> &'static SkillManifest;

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
            model_free: false,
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

    /// Authored help contribution for the `voice-help` capability. The
    /// orchestrator's `HelpCatalog` collects these from registered skills
    /// at boot — the same seam as `system_prompt_fragment`, so the help
    /// surface can never describe a skill that isn't registered. `None`
    /// (the default) means "this skill offers no help topic".
    fn help_fragment(&self) -> Option<&'static radiobox_common::help_topics::HelpTopic> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    struct StubCtx;
    impl SkillContext for StubCtx {}

    struct StubSkillWithManifest;

    static STUB_MANIFEST: SkillManifest = SkillManifest {
        claims_via_regex: true,
        picker_advertised: false,
        aggregator_order: Some(0),
        before: &[],
    };

    #[async_trait]
    impl Skill<StubCtx> for StubSkillWithManifest {
        fn id(&self) -> &'static str {
            "stub"
        }
        fn manifest(&self) -> &'static SkillManifest {
            &STUB_MANIFEST
        }
        async fn try_dispatch(
            &self,
            _ctx: &StubCtx,
            _utt: &Utterance,
        ) -> Option<Result<SkillOutcome, SkillFailure>> {
            None
        }
    }

    #[test]
    fn manifest_is_send_sync_and_reachable_through_dyn_skill() {
        assert_send_sync::<SkillManifest>();
        let skill: Box<dyn Skill<StubCtx>> = Box::new(StubSkillWithManifest);
        let m = skill.manifest();
        assert!(m.claims_via_regex);
        assert!(!m.picker_advertised);
        assert_eq!(m.aggregator_order, Some(0));
        assert!(m.before.is_empty());
    }

    #[test]
    fn intent_via_serialises_lowercase() {
        assert_eq!(
            serde_json::to_string(&IntentVia::Regex).unwrap(),
            "\"regex\""
        );
        assert_eq!(serde_json::to_string(&IntentVia::Llm).unwrap(), "\"llm\"");
        assert_eq!(serde_json::to_string(&IntentVia::None).unwrap(), "\"none\"");
    }

    #[test]
    fn utterance_text_constructs_with_text() {
        let utt = Utterance::text("hi");
        assert_eq!(utt.text, "hi");
    }

    fn clarification_fixture() -> Clarification {
        Clarification {
            skill: "bbc".to_string(),
            kind: ClarificationKind::PickFrom,
            candidates: vec![Candidate {
                id: "ep1".to_string(),
                label: "Episode 1".to_string(),
            }],
            original_query: "the archers".to_string(),
            prompt_spoken: "find one you haven't heard?".to_string(),
            rounds_used: 0,
            on_dismiss: None,
        }
    }

    #[test]
    fn clarification_without_on_dismiss_omits_the_field_from_json() {
        let json = serde_json::to_value(clarification_fixture()).unwrap();
        assert!(
            json.get("on_dismiss").is_none(),
            "on_dismiss must be absent when None: {json}"
        );
        let back: Clarification = serde_json::from_value(json).unwrap();
        assert_eq!(back.on_dismiss, None);
    }

    #[test]
    fn clarification_with_on_dismiss_round_trips() {
        let candidate = Candidate {
            id: "latest".to_string(),
            label: "Latest episode".to_string(),
        };
        let mut c = clarification_fixture();
        c.on_dismiss = Some(DismissFallback::RunCandidate {
            candidate: candidate.clone(),
        });
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["on_dismiss"]["kind"], "run_candidate");
        let back: Clarification = serde_json::from_value(json).unwrap();
        assert_eq!(
            back.on_dismiss,
            Some(DismissFallback::RunCandidate { candidate })
        );
    }

    #[test]
    fn clarification_deserialises_legacy_json_without_on_dismiss() {
        let raw = r#"{"skill":"bbc","kind":"which_station","candidates":[],
            "original_query":"q","prompt_spoken":"p","rounds_used":0}"#;
        let c: Clarification = serde_json::from_str(raw).unwrap();
        assert_eq!(c.on_dismiss, None);
    }

    #[test]
    fn shopping_item_kind_label_matches_its_wire_form_and_is_not_open() {
        let kind = ClarificationKind::ShoppingItem;
        assert_eq!(kind.as_str(), "shopping_item");
        assert_eq!(serde_json::to_value(kind).unwrap(), "shopping_item");
        let back: ClarificationKind = serde_json::from_str("\"shopping_item\"").unwrap();
        assert_eq!(back, kind);
        assert!(!kind.is_open());
    }

    #[test]
    fn only_a_stored_or_flagged_claim_is_resolved_without_a_model() {
        assert!(!Claim::empty().with_diagnostic("bbc-keyword").resolved_without_model());
        assert!(Claim::empty().model_free().resolved_without_model());
        let resolved = crate::types::ResolvedCommand {
            playable: crate::types::ResolvedPlayable::AddToShoppingList("milk".into()),
            heard_text: "add milk to the shopping list".into(),
        };
        assert!(Claim::empty().with_resolved(resolved).resolved_without_model());
        let stored = Claim {
            stored_result: Some(Ok(SkillOutcome::no_match())),
            ..Claim::empty()
        };
        assert!(stored.resolved_without_model());
    }

    #[test]
    fn skill_failure_silent_clears_speak_flag() {
        let f = SkillFailure::new(SkillFailureKind::Internal, "x").silent();
        assert!(!f.speak_error_on_failure);
    }
}
