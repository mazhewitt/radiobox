//! No-wake follow-up resolution.
//!
//! Turns a captured `source=follow_up` reply (a reply spoken into the open
//! mic WITHOUT a wake word, while the conversation holds an outstanding
//! [`Clarification`]) into a routing [`FollowUpAction`] for the `/listen`
//! executor to carry out.
//!
//! The resolution order is layered and short-circuits at the first class
//! that matches (design "The decision logic" / spec `continued-conversation`
//! §"resolved by a layered order"):
//!
//! 1. **Stop / playback-control** (ASR-first pre-check) — a bare `stop` /
//!    `cancel` is a real command, honoured source-independently; it closes
//!    the window. NOT a dismissal (it must stop the ducked playback).
//! 2. **Dismissal** (ASR-first pre-check) — a bare rejection ("nothing" /
//!    "not that" / …) closes the window with a brief ack and runs nothing.
//! 3. **Decider** (one constrained Gemma call) — a DECIDER, not an
//!    extractor: it never emits a tool call or extracts arguments, it only
//!    classifies into `answer{candidate_id}` | `command` | `unrelated`.
//!    - `answer{id}` (class 3): valid only on a CLOSED prompt and only when
//!      `id` is in the offered candidate set — anti-hallucination.
//!    - `command` (class 2): route the raw utterance back through the
//!      picker; the executor applies the open-mic guardrail
//!      ([`decide_command_arm`]) — picker-confident-or-discard, NO
//!      aggregator net.
//!    - `unrelated` (class 4): NOT terminal. The reply falls through to
//!      the SAME class-2 command arm (raw utterance → picker + the
//!      [`decide_command_arm`] guardrail), because the decider mislabels
//!      real commands spoken into a yes/no window as `unrelated`
//!      (`.scratch/archive/follow-up-window-real-command-discarded/01`). A routable
//!      command runs as a new same-session turn (window closes); genuine
//!      cross-talk fails the guardrail and is discarded with the window
//!      left open, exactly as before. The span attr `follow_up_decider`
//!      keeps the two origins ("unrelated" vs "command") distinguishable.
//!
//! A decider error (LLM unreachable / unparseable) fails SAFE to a discard.
//!
//! The pure functions here ([`precheck`], [`classify`], [`decide_command_arm`],
//! [`window_effect`]) carry the whole decision so the routing/state matrix
//! (Groups 9–10) is deterministic without a live model; [`FollowUpDecider`]
//! is the injectable seam (real = [`GemmaDecider`]; tests supply a fake).

use async_trait::async_trait;

use radiobox_voice::skill::{Candidate, Clarification, DismissFallback};
use radiobox_voice::VoiceConfig;

/// The decider's constrained verdict. DECIDER, not extractor — there is no
/// variant carrying a tool name or extracted arguments (the
/// decider-not-extractor contract is enforced by this type's shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowUpDecision {
    /// The reply selects one of the offered candidates. Carries ONLY the
    /// candidate id — never arguments. Valid for a closed prompt only.
    Answer { candidate_id: String },
    /// The reply is a complete, self-contained command (route via picker).
    Command,
    /// The reply neither answers the question nor parses as a command.
    Unrelated,
}

/// Why the decider could not produce a decision (LLM unreachable, empty or
/// unparseable output). Resolves fail-safe to a discard.
#[derive(Debug, Clone)]
pub struct DeciderError(pub String);

/// ASR-first pre-check result, computed BEFORE any LLM call so safety-
/// critical replies (stop, dismissal) never depend on the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreCheck {
    /// A bare stop / playback-control command — honour source-independently.
    Stop,
    /// A bare dismissal ("nothing" / "not that" / …).
    Dismissal,
    /// A bare courtesy phrase ("thank you" / "cheers") — the user is
    /// signing off, not answering. Closes the window SILENTLY (a courtesy
    /// gets no ack; the dismissal's "Okay." would talk over the sign-off).
    /// Tested AFTER the dismissal check so "no thank you" keeps its
    /// existing negative meaning.
    Courtesy,
    /// A bare affirmative ("yes" / "go on then" / …) on a yes/no offer — a
    /// window that names exactly one candidate AND declares a dismissal
    /// fallback. Resolves to that one candidate without the decider.
    Accept,
    /// A positional reply ("the first one" / "the second" / "the last one")
    /// on a closed window with ≥2 candidates. Carries the 1-BASED position
    /// of the chosen candidate. Resolves without the decider.
    Ordinal(usize),
    /// Neither — hand the reply to the decider.
    Continue,
}

/// The resolved routing action for the `/listen` executor to carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowUpAction {
    /// Pre-check stop: stop the ducked prior playback, close the window.
    Stop,
    /// Class 1 dismissal: brief canned ack, close the window, run nothing.
    Dismiss,
    /// Courtesy sign-off: close the window, run nothing, say nothing.
    Courtesy,
    /// Class 3: re-enter the originating skill with the chosen candidate.
    RunAnswer { skill: String, candidate: Candidate },
    /// Class 2: route the raw utterance through the picker. The executor
    /// applies the open-mic guardrail via [`decide_command_arm`] — if the
    /// picker is unsure or scoped dispatch yields no tool, the command is
    /// DISCARDED (never escalated to the aggregator).
    RunCommand { utterance: String },
    /// Invalid answer id / answer-on-open-prompt / decider error / a
    /// class-2 command the guardrail could not route:
    /// discard without dispatch; the window stays open until its deadline.
    Discard,
}

/// Outcome of routing a class-2 command through the picker + scoped
/// dispatch — the open-mic guardrail. A no-wake capture clears a HIGHER
/// certainty bar than a wake-initiated turn (no wake word = weaker evidence
/// the user addressed the device), so anything short of a confident route
/// is dropped rather than guessed.
///
/// `.scratch/bbc-resume-after-pause/03` (decided 2026-11-11) adds two arms on
/// top of run-or-discard: a reply the picker hands BACK to the skill that
/// asked an OPEN question is that question's answer (rule 1), and a reply the
/// box confidently acted on never fails silently (rule 2). Only a reply the
/// picker cannot place stays a silent discard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandArmAction {
    /// Picker confidently routed AND scoped dispatch produced a tool — run.
    Run,
    /// Picker unsure (InvalidResponse / aggregator id) — DISCARD, silently,
    /// window held. Never the aggregator net.
    Discard,
    /// Rule 1: the picker routed the reply to the skill that asked an OPEN
    /// question, but the skill could not use it as a bare command — re-enter
    /// that skill with the reply framed as its request (`request`).
    AnswerOpenPrompt { request: String },
    /// Rule 2: the picker confidently routed the reply (or it was answered)
    /// and the skill then failed — close the window and say so.
    FailAloud,
}

/// Effect of an action on the conversation window + the one-round counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEffect {
    /// Resolve: close the window and run as a new SAME-session turn
    /// (epoch++), consuming the one allowed follow-up round.
    ResolveNewTurn,
    /// Close the window WITHOUT a new turn (dismissal / stop).
    CloseNoTurn,
    /// Leave the window open; do NOT consume the round (discard — cross-talk,
    /// unparseable, unroutable command).
    Leave,
}

/// Normalise a reply for anchored ASR-first matching: lowercased, ALL
/// punctuation removed (including interior — so "don't worry" → "dont
/// worry", matching the dismissal list), and whitespace collapsed. Removing
/// (not space-substituting) punctuation keeps contractions one word.
fn normalize(reply: &str) -> String {
    let cleaned: String = reply
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Bare stop / playback-control utterances. EXACT (normalised) matches only
/// — "stop the timer" is a full command and goes to the decider, not here.
const STOP_PHRASES: &[&str] = &[
    "stop",
    "cancel",
    "stop it",
    "cancel that",
    "quiet",
    "be quiet",
];

/// Bare dismissals. EXACT (normalised) matches only. Deliberately excludes
/// `stop`/`cancel` (those are the stop pre-check above).
const DISMISSALS: &[&str] = &[
    "nothing",
    "no",
    "no thanks",
    "no thank you",
    "nope",
    "not that",
    "never mind",
    "nevermind",
    "forget it",
    "leave it",
    "dont worry",
    "dont worry about it",
];

/// ASR-first pre-check (no LLM). Stop is tested BEFORE dismissal so a bare
/// "stop" resolves the stop/dismissal conflict in favour of stopping.
pub fn precheck(reply: &str) -> PreCheck {
    let norm = normalize(reply);
    if STOP_PHRASES.contains(&norm.as_str()) {
        return PreCheck::Stop;
    }
    if DISMISSALS.contains(&norm.as_str()) {
        return PreCheck::Dismissal;
    }
    // AFTER the dismissal check on purpose: "no thank you" / "no thanks"
    // are dismissals and keep that meaning inside a window.
    if crate::courtesy::is_courtesy_phrase(reply) {
        return PreCheck::Courtesy;
    }
    PreCheck::Continue
}

/// Replies that are not bare rejections but mean "do the fallback thing
/// instead of answering the question" — "play it anyway" / "the latest" to
/// the unheard-episode offer (`episode-navigation`, task 4.7). EXACT
/// (normalised) matches only.
///
/// These are honoured ONLY on a window that declares a
/// [`DismissFallback`] (i.e. one where a dismissal RUNS something). A
/// window without a fallback dismisses into "runs nothing", where treating
/// "play it anyway" as a dismissal would throw the reply away, so there
/// they still go to the decider unchanged.
///
/// Why here and not via the decider: the fallback candidate is deliberately
/// NOT in `candidates` (the offer's spoken prompt names exactly one
/// episode), so `classify`'s anti-hallucination membership guard discards an
/// `answer:<fallback id>`. Widening the candidate set for the decider alone
/// would desynchronise the offered set from the spoken prompt; this list
/// keeps the prompt single-candidate and stays deterministic (no LLM).
const DISMISS_FALLBACK_PHRASES: &[&str] = &[
    "play it anyway",
    "just play it",
    "play it",
    "the latest",
    "play the latest",
    "the latest one",
];

/// Bare affirmatives for a yes/no offer. EXACT (normalised) matches only.
/// Honoured ONLY on a window that is a yes/no offer: exactly one candidate.
/// On any other closed window "yes" is not an answer (which of three
/// stations is "yes"?) and still goes to the decider. A declared dismissal
/// fallback is deliberately NOT required — "that's the newest one, shall I
/// play the one before?" runs nothing on "no" (episode-navigation D3) but is
/// still a yes/no question, and its acceptance must not depend on the model.
///
/// Why deterministic: the live decider (gemma4 e4b nvfp4, 2026-09-12, temp 0)
/// maps "yes" correctly but "go on then" to `unrelated`, so an idiomatic
/// acceptance was discarded and the window sat open. Same rationale as the
/// dismissal list: the two replies the whole feature turns on ("yes"/"no")
/// must not depend on the model's mood.
const AFFIRMATIVES: &[&str] = &[
    "yes",
    "yes please",
    "yeah",
    "yep",
    "yup",
    "sure",
    "ok",
    "okay",
    "go on",
    "go on then",
    "please",
    "yes do",
    "do that",
];

/// Parse a positional reply into a 1-BASED candidate position, given the
/// number of offered candidates. Deterministic, case/punctuation-insensitive
/// (via [`normalize`]), tolerating an optional leading "play" and/or "the"
/// and a trailing "one" ("play the second one" → 2).
///
/// Why deterministic: the ambiguous-topic window offers THREE candidates and
/// "the second one" is the commonest reply to it; sending the whole feature's
/// central reply through the LLM decider repeats the "go on then" failure
/// (see [`AFFIRMATIVES`]) on a bigger surface.
///
/// A BARE cardinal ("one", "two") is deliberately NOT an ordinal — "one" is a
/// plausible bare answer to other questions. It is accepted only after an
/// explicit "number" ("number two"). A position beyond `count` is NOT claimed
/// (returns `None`) and falls through to the decider unchanged; "last" is the
/// final candidate whatever the count.
fn parse_ordinal(reply: &str, count: usize) -> Option<usize> {
    let norm = normalize(reply);
    let mut words: Vec<&str> = norm.split_whitespace().collect();
    if words.first() == Some(&"play") {
        words.remove(0);
    }
    if words.first() == Some(&"the") {
        words.remove(0);
    }
    // "number two" — the only place a bare cardinal counts.
    if words.first() == Some(&"number") {
        let n = match words.get(1) {
            Some(&"one") | Some(&"1") => 1,
            Some(&"two") | Some(&"2") => 2,
            Some(&"three") | Some(&"3") => 3,
            _ => return None,
        };
        if words.len() != 2 {
            return None;
        }
        return (n <= count).then_some(n);
    }
    // Trailing "one" is a filler ("the second one"), but only where a word
    // precedes it — a bare "one" is not an ordinal.
    if words.len() >= 2 && words.last() == Some(&"one") {
        words.pop();
    }
    if words.len() != 1 {
        return None;
    }
    let n = match words[0] {
        "first" | "1st" => 1,
        "second" | "2nd" => 2,
        "third" | "3rd" => 3,
        "last" => count,
        _ => return None,
    };
    (n <= count).then_some(n)
}

/// True for a window whose whole answer space is "yes" or "no": exactly one
/// offered candidate. What the "no" does (a declared fallback, or nothing) is
/// a separate question — see [`DISMISS_FALLBACK_PHRASES`].
fn is_yes_no_offer(pending: &Clarification) -> bool {
    pending.candidates.len() == 1
}

/// [`precheck`] plus the window-aware fallback synonyms and affirmatives.
/// This is what the executor calls; [`precheck`] remains the
/// window-independent core.
pub fn precheck_in_window(pending: &Clarification, reply: &str) -> PreCheck {
    let pre = precheck(reply);
    if pre != PreCheck::Continue {
        return pre;
    }
    let norm = normalize(reply);
    // The dismissal synonyms only mean "dismiss" where a dismissal RUNS
    // something; without a fallback "play it anyway" must reach the decider
    // rather than be discarded.
    if pending.on_dismiss.is_some() && DISMISS_FALLBACK_PHRASES.contains(&norm.as_str()) {
        return PreCheck::Dismissal;
    }
    if is_yes_no_offer(pending) && AFFIRMATIVES.contains(&norm.as_str()) {
        return PreCheck::Accept;
    }
    // Ordinals need a closed window with a position to choose BETWEEN: a
    // one-candidate window is the yes/no offer above (where "the second one"
    // names nothing), and an open prompt has no candidate set at all.
    if !pending.kind.is_open() && pending.candidates.len() >= 2 {
        if let Some(pos) = parse_ordinal(reply, pending.candidates.len()) {
            return PreCheck::Ordinal(pos);
        }
    }
    PreCheck::Continue
}

/// Resolve the reply to a routing action, given the pre-check result and the
/// decider's verdict (or error). Pure: the whole layered order + answer
/// validation + open/closed answer-space rule + fail-safe lives here.
pub fn classify(
    pending: &Clarification,
    reply: &str,
    pre: PreCheck,
    decision: Result<FollowUpDecision, DeciderError>,
) -> FollowUpAction {
    match pre {
        PreCheck::Stop => return FollowUpAction::Stop,
        PreCheck::Courtesy => return FollowUpAction::Courtesy,
        PreCheck::Dismissal => {
            // A window MAY declare what its dismissal does. With a fallback,
            // "no" resolves into the originating skill with the declared
            // candidate (same path as an accepted answer); without one, the
            // dismissal closes the window and runs nothing, as before. Stop
            // is tested above, so a bare "stop" never reaches the fallback.
            return match pending.on_dismiss.as_ref() {
                Some(DismissFallback::RunCandidate { candidate }) => FollowUpAction::RunAnswer {
                    skill: pending.skill.clone(),
                    candidate: candidate.clone(),
                },
                None => FollowUpAction::Dismiss,
            };
        }
        PreCheck::Accept => {
            // Only minted by `precheck_in_window` for a one-candidate offer;
            // guard again so a stray `Accept` on a multi-candidate window can
            // never pick a candidate the user did not name.
            if let [candidate] = pending.candidates.as_slice() {
                return FollowUpAction::RunAnswer {
                    skill: pending.skill.clone(),
                    candidate: candidate.clone(),
                };
            }
            // The decider never ran for a pre-check hit, so `decision` is a
            // placeholder — never read it as a verdict. Discard outright.
            return FollowUpAction::Discard;
        }
        PreCheck::Ordinal(pos) => {
            // Guard again (as for `Accept`) so a stray out-of-range ordinal
            // can never index past the offered set.
            if let Some(candidate) = pos.checked_sub(1).and_then(|i| pending.candidates.get(i)) {
                return FollowUpAction::RunAnswer {
                    skill: pending.skill.clone(),
                    candidate: candidate.clone(),
                };
            }
            // As for `Accept`: no verdict exists, so discard rather than
            // route the placeholder through the command arm.
            return FollowUpAction::Discard;
        }
        PreCheck::Continue => {}
    }

    // Decider error → fail safe (never crash the turn, never guess).
    let decision = match decision {
        Ok(d) => d,
        Err(_) => return FollowUpAction::Discard,
    };

    match decision {
        FollowUpDecision::Answer { candidate_id } => {
            // An OPEN prompt ("what would you like to play?") has no closed
            // candidate set; an `answer{id}` against it is invalid — only a
            // command or `unrelated` is meaningful there.
            if pending.kind.is_open() {
                return FollowUpAction::Discard;
            }
            // Anti-hallucination: the id MUST be one we offered.
            match pending.candidates.iter().find(|c| c.id == candidate_id) {
                Some(c) => FollowUpAction::RunAnswer {
                    skill: pending.skill.clone(),
                    candidate: c.clone(),
                },
                None => FollowUpAction::Discard,
            }
        }
        FollowUpDecision::Command => FollowUpAction::RunCommand {
            utterance: reply.to_string(),
        },
        // `unrelated` is NOT terminal. A real command the decider mislabels
        // must still reach the class-2 routing guardrail
        // (`.scratch/archive/follow-up-window-real-command-discarded/01`, decided
        // 2026-09-21): the utterance falls through to normal routing. The
        // window closes only if that routing runs something; when the
        // guardrail (`decide_command_arm`) cannot route it — genuine
        // cross-talk — it is discarded there and the window stays open.
        FollowUpDecision::Unrelated => FollowUpAction::RunCommand {
            utterance: reply.to_string(),
        },
    }
}

/// How the picker-only route's dispatch of a class-2 reply went — the input
/// rule 1 needs to tell "the skill could not read this as a command" (re-enter
/// it as the open question's answer) from "the skill acted on it and failed"
/// (a real not-found / infra failure: voice it once, never retry it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutedDispatch {
    /// The dispatch succeeded.
    Ran,
    /// The skill extracted no usable tool (no tool call / missing or bad
    /// argument): it did nothing and said nothing.
    NoTool,
    /// The skill acted and failed (not found, resolver/LLM unreachable, …),
    /// or already voiced its failure.
    Failed,
}

impl RoutedDispatch {
    /// Classify a routed dispatch result. `NoTool` only for a silent,
    /// tool-less `Internal` failure — the shape bbc's scoped extraction maps
    /// `NoToolCall` / `MissingArgument` / `BadArgument` to. Anything that
    /// named a tool, spoke, or carries another kind (`UnknownEntity`,
    /// `OllamaUnreachable`, …) is `Failed`.
    pub fn of(result: &Result<radiobox_voice::SkillOutcome, radiobox_voice::SkillFailure>) -> Self {
        match result {
            Ok(_) => RoutedDispatch::Ran,
            Err(f)
                if f.kind == radiobox_voice::SkillFailureKind::Internal
                    && f.tool.is_none()
                    && f.existing_error_tts.is_none()
                    && f.confirmation_tts.is_none() =>
            {
                RoutedDispatch::NoTool
            }
            Err(_) => RoutedDispatch::Failed,
        }
    }
}

/// The open-mic guardrail for the class-2 command arm. `routed` is the skill
/// the picker-only route dispatched to and how that dispatch went (`None`
/// when the picker was unsure or picked the aggregator).
///
/// - not placed → [`CommandArmAction::Discard`] (silent, window held);
/// - placed and ran → [`CommandArmAction::Run`];
/// - placed on the skill that asked an OPEN prompt, which could not read it
///   as a command (no tool) → [`CommandArmAction::AnswerOpenPrompt`]
///   (rule 1), unless the reply is already in that skill's request shape
///   (re-entering would only repeat the same failure);
/// - otherwise placed and failed → [`CommandArmAction::FailAloud`] (rule 2)
///   — including a skill that acted on the bare reply and failed for real,
///   which is never retried.
pub fn decide_command_arm(
    pending: &Clarification,
    reply: &str,
    routed: Option<(&str, RoutedDispatch)>,
) -> CommandArmAction {
    match routed {
        None => CommandArmAction::Discard,
        Some((_, RoutedDispatch::Ran)) => CommandArmAction::Run,
        Some((skill, RoutedDispatch::NoTool))
            if pending.kind.is_open() && skill == pending.skill =>
        {
            match frame_open_prompt_answer(&pending.skill, reply) {
                Some(request) => CommandArmAction::AnswerOpenPrompt { request },
                None => CommandArmAction::FailAloud,
            }
        }
        Some(_) => CommandArmAction::FailAloud,
    }
}

/// Frame a bare answer to an OPEN prompt as the asking skill's request:
/// "From Our Own Correspondent." answering bbc's "what would you like to
/// play?" is "play From Our Own Correspondent.". `None` when the skill has
/// no answer framing (only bbc today — Spotify's open prompt is not wired)
/// or the reply already carries the verb.
pub fn frame_open_prompt_answer(skill: &str, reply: &str) -> Option<String> {
    let reply = reply.trim();
    if skill != "bbc" || reply.is_empty() {
        return None;
    }
    let first = reply
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if first == "play" {
        return None;
    }
    Some(format!("play {reply}"))
}

/// What an action does to the conversation window + round counter.
///
/// For `RunCommand` the returned effect is **provisional** —
/// `ResolveNewTurn` ASSUMES the command routes. The executor MUST NOT use
/// this value for `RunCommand`; once the command arm is known it MUST call
/// [`command_arm_window_effect`] instead (so an unroutable command becomes
/// `Leave` and does NOT consume the round — spec: only a RESOLVED follow-up
/// consumes the round). Returning `ResolveNewTurn` here keeps `RunAnswer`
/// (which always resolves) terse; `RunCommand` callers are steered to the
/// dedicated helper by this doc + the executor contract.
pub fn window_effect(action: &FollowUpAction) -> WindowEffect {
    match action {
        FollowUpAction::Stop | FollowUpAction::Dismiss | FollowUpAction::Courtesy => {
            WindowEffect::CloseNoTurn
        }
        FollowUpAction::RunAnswer { .. } | FollowUpAction::RunCommand { .. } => {
            WindowEffect::ResolveNewTurn
        }
        FollowUpAction::Discard => WindowEffect::Leave,
    }
}

/// The window effect for a `RunCommand` AFTER the command arm is decided:
/// `Run` / `AnswerOpenPrompt` / `FailAloud` resolve (close + new turn +
/// consume the round), `Discard` leaves
/// the window open and does NOT consume the round. The executor uses this
/// for every `RunCommand`, never the provisional [`window_effect`] value.
pub fn command_arm_window_effect(arm: CommandArmAction) -> WindowEffect {
    match arm {
        CommandArmAction::Run
        | CommandArmAction::AnswerOpenPrompt { .. }
        | CommandArmAction::FailAloud => WindowEffect::ResolveNewTurn,
        CommandArmAction::Discard => WindowEffect::Leave,
    }
}

/// The injectable decider seam. The real implementation makes ONE narrow
/// Gemma call; tests supply a deterministic fake (see the module tests and
/// the Group 9–10 matrix).
#[async_trait]
pub trait FollowUpDecider: Send + Sync {
    async fn decide(
        &self,
        pending: &Clarification,
        reply: &str,
    ) -> Result<FollowUpDecision, DeciderError>;
}

/// Production decider: one constrained single-token call to Gemma.
///
/// Uses `pick_skill` (temperature 0.0, `num_predict: 16`), NOT
/// `chat_text`: the decision is a one-token classification, and
/// `chat_text`'s prose tuning (temperature 0.2) made it stochastic —
/// borderline replies like "bbc, radio 4" flipped command↔unrelated
/// between runs, discarding valid follow-ups (caught by the clarify e2e
/// inside `make test-all`, 2026-07-14).
pub struct GemmaDecider {
    pub voice_config: VoiceConfig,
}

#[async_trait]
impl FollowUpDecider for GemmaDecider {
    async fn decide(
        &self,
        pending: &Clarification,
        reply: &str,
    ) -> Result<FollowUpDecision, DeciderError> {
        let system = build_decider_prompt(pending);
        let raw = radiobox_voice::ollama::pick_skill(&system, reply, &self.voice_config)
            .await
            .map_err(|e| DeciderError(e.to_string()))?;
        parse_decision(&raw)
            .ok_or_else(|| DeciderError(format!("unparseable decider output: {raw}")))
    }
}

/// Resolve the decider's verdict for a `PreCheck::Continue` reply,
/// short-circuiting the LLM call for a deterministic closed-vocab match.
///
/// Class-3 replies on an OPEN prompt (no candidate set — e.g. "what would
/// you like to play?") are classified `command` by the decider today, but
/// the decider is an LLM and is sensitive to the ASR transcript's exact
/// casing/punctuation shape: a bump from small.en to medium.en changed how
/// a canonical reply like "BBC Radio 4" gets transcribed (e.g. lowercase,
/// no trailing period) and the SAME reply flipped `command` → `unrelated`
/// at temp-0 (verified A/B, 2026-07-24). Rather than chase the LLM's
/// robustness to casing, this makes the common case deterministic: before
/// asking Gemma, check whether the reply is a closed-vocab live-station
/// phrase the BBC skill's regex claim machinery would recognise anyway
/// (the same regex `try_dispatch`/`claim` uses on a normal wake turn,
/// case/punctuation-insensitive via `normalise_utterance`). If so, treat it
/// as `Command` without consulting the decider — canonical replies become
/// immune to ASR model shape. Anything the regex doesn't recognise still
/// goes to the decider unchanged (closed prompts always do, too — the
/// regex short-circuit is scoped to the open-prompt command arm where this
/// bug lives).
pub async fn resolve_decision(
    decider: &dyn FollowUpDecider,
    pending: &Clarification,
    reply: &str,
    pre: PreCheck,
) -> Result<FollowUpDecision, DeciderError> {
    if pre != PreCheck::Continue {
        // Stop/Dismissal short-circuit before classify() even looks at the
        // decision value — placeholder ignored by classify().
        return Ok(FollowUpDecision::Unrelated);
    }
    if pending.kind.is_open() && crate::skills::bbc::BbcSkill::claims_live_station(reply) {
        return Ok(FollowUpDecision::Command);
    }
    decider.decide(pending, reply).await
}

/// Build the constrained decider system prompt. Emphasises decider-not-
/// extractor (no tool calls, no argument extraction) to avoid the nvfp4
/// "imagine a famous programme" hallucination (see memory
/// `gemma-nvfp4-think-false-hallucination`).
fn build_decider_prompt(pending: &Clarification) -> String {
    let mut s = String::new();
    s.push_str(
        "You are deciding how to handle a short reply the user gave to a question. \
         Do NOT answer the reply, do NOT call any tool, do NOT extract details. \
         Reply with EXACTLY ONE of the following tokens and nothing else:\n",
    );
    if pending.kind.is_open() {
        // Open prompt: no candidate set — only command / unrelated.
        s.push_str("- command — the reply is a complete, self-contained command\n");
        s.push_str("- unrelated — the reply is none of the above\n");
    } else {
        s.push_str("- answer:<id> — the reply chooses one of these options (use its exact id):\n");
        for c in &pending.candidates {
            s.push_str("    ");
            s.push_str(&c.id);
            s.push_str(" — ");
            s.push_str(&c.label);
            s.push('\n');
        }
        s.push_str("- command — the reply is a different complete, self-contained command\n");
        s.push_str("- unrelated — the reply is none of the above\n");
    }
    // `prompt_spoken` is context, not instructions. Bound its length so a
    // long (or adversarially-constructed) prompt can't dominate the menu /
    // inject fake option lines. First consumer = short BBC canned strings.
    s.push_str("\nThe question asked was: ");
    let q: String = pending.prompt_spoken.chars().take(200).collect();
    s.push_str(&q);
    s
}

/// Parse the decider's output into a [`FollowUpDecision`]. Strips markdown
/// fences (nvfp4 ignores `response_format` and fences output — see memory
/// `gemma-nvfp4-json-fencing`), lowercases, and matches STRICTLY on the
/// leading token — NO whole-string `contains`, because nvfp4 emits
/// explanatory prose (memory `gemma-nvfp4-think-false-hallucination`) and a
/// sentence like "this is not a command" must NOT be read as `Command`.
/// Anything that isn't a clean leading `answer:<id>` / `command` /
/// `unrelated` returns `None` (→ `DeciderError` → fail-safe discard).
pub(crate) fn parse_decision(raw: &str) -> Option<FollowUpDecision> {
    let cleaned = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let lower = cleaned.to_lowercase();

    // `answer` prefix — only when followed by `:`/whitespace/end (so
    // "answering…" is NOT an answer). The id is the first id-shaped token
    // after the colon/space, tolerating nvfp4 padding ("answer: radio4").
    if lower.starts_with("answer") {
        let after = &lower["answer".len()..];
        if after.is_empty() || after.starts_with(':') || after.starts_with(char::is_whitespace) {
            let rest = after.trim_start_matches(|c: char| c == ':' || c.is_whitespace());
            let id: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if id.is_empty() {
                return None;
            }
            return Some(FollowUpDecision::Answer { candidate_id: id });
        }
    }

    let first = lower.split_whitespace().next().unwrap_or("");
    match first {
        "command" => Some(FollowUpDecision::Command),
        "unrelated" => Some(FollowUpDecision::Unrelated),
        _ => None,
    }
}

#[cfg(test)]
#[path = "follow_up_tests.rs"]
mod tests;
