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
//!    - `unrelated` (class 4): discard, leave the window open.
//!
//! A decider error (LLM unreachable / unparseable) fails SAFE to a discard.
//!
//! The pure functions here ([`precheck`], [`classify`], [`decide_command_arm`],
//! [`window_effect`]) carry the whole decision so the routing/state matrix
//! (Groups 9–10) is deterministic without a live model; [`FollowUpDecider`]
//! is the injectable seam (real = [`GemmaDecider`]; tests supply a fake).

use async_trait::async_trait;

use radiobox_voice::skill::{Candidate, Clarification};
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
    /// Class 3: re-enter the originating skill with the chosen candidate.
    RunAnswer { skill: String, candidate: Candidate },
    /// Class 2: route the raw utterance through the picker. The executor
    /// applies the open-mic guardrail via [`decide_command_arm`] — if the
    /// picker is unsure or scoped dispatch yields no tool, the command is
    /// DISCARDED (never escalated to the aggregator).
    RunCommand { utterance: String },
    /// Class 4 / invalid answer id / answer-on-open-prompt / decider error:
    /// discard without dispatch; the window stays open until its deadline.
    Discard,
}

/// Outcome of routing a class-2 command through the picker + scoped
/// dispatch — the open-mic guardrail. A no-wake capture clears a HIGHER
/// certainty bar than a wake-initiated turn (no wake word = weaker evidence
/// the user addressed the device), so anything short of a confident route
/// is dropped rather than guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandArmAction {
    /// Picker confidently routed AND scoped dispatch produced a tool — run.
    Run,
    /// Picker unsure (InvalidResponse) OR scoped dispatch produced no tool
    /// (NoToolCall / low-confidence) — DISCARD. Never the aggregator net.
    Discard,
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
        PreCheck::Dismissal => return FollowUpAction::Dismiss,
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
        FollowUpDecision::Unrelated => FollowUpAction::Discard,
    }
}

/// The open-mic guardrail for the class-2 command arm. `picked` is true iff
/// the picker returned `Picked` (vs `InvalidResponse`); `scoped_produced_tool`
/// is true iff the originating scoped dispatch produced a tool (vs
/// `NoToolCall` / low-confidence). Anything short of both → DISCARD.
pub fn decide_command_arm(picked: bool, scoped_produced_tool: bool) -> CommandArmAction {
    if picked && scoped_produced_tool {
        CommandArmAction::Run
    } else {
        CommandArmAction::Discard
    }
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
        FollowUpAction::Stop | FollowUpAction::Dismiss => WindowEffect::CloseNoTurn,
        FollowUpAction::RunAnswer { .. } | FollowUpAction::RunCommand { .. } => {
            WindowEffect::ResolveNewTurn
        }
        FollowUpAction::Discard => WindowEffect::Leave,
    }
}

/// The window effect for a `RunCommand` AFTER the command arm is decided:
/// `Run` resolves (close + new turn + consume the round), `Discard` leaves
/// the window open and does NOT consume the round. The executor uses this
/// for every `RunCommand`, never the provisional [`window_effect`] value.
pub fn command_arm_window_effect(arm: CommandArmAction) -> WindowEffect {
    match arm {
        CommandArmAction::Run => WindowEffect::ResolveNewTurn,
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
fn parse_decision(raw: &str) -> Option<FollowUpDecision> {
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
mod tests {
    use super::*;
    use radiobox_voice::skill::ClarificationKind;

    fn closed(candidates: &[(&str, &str)]) -> Clarification {
        Clarification {
            skill: "bbc".to_string(),
            kind: ClarificationKind::WhichStation,
            candidates: candidates
                .iter()
                .map(|(id, label)| Candidate {
                    id: id.to_string(),
                    label: label.to_string(),
                })
                .collect(),
            original_query: "the archers omnibus".to_string(),
            prompt_spoken: "which station?".to_string(),
            rounds_used: 0,
        }
    }

    fn open() -> Clarification {
        Clarification {
            skill: "bbc".to_string(),
            kind: ClarificationKind::RepeatThat,
            candidates: vec![],
            original_query: "the archers omnibus".to_string(),
            prompt_spoken: "what would you like to play?".to_string(),
            rounds_used: 0,
        }
    }

    // ---- pre-check (3.1) ----

    #[test]
    fn precheck_stop_before_dismissal() {
        assert_eq!(precheck("stop"), PreCheck::Stop);
        assert_eq!(precheck("Stop."), PreCheck::Stop);
        assert_eq!(precheck("cancel"), PreCheck::Stop);
    }

    #[test]
    fn precheck_dismissals() {
        assert_eq!(precheck("nothing"), PreCheck::Dismissal);
        assert_eq!(precheck("not that"), PreCheck::Dismissal);
        assert_eq!(precheck("never mind"), PreCheck::Dismissal);
        // Contraction: interior apostrophe must normalise away so the
        // anchored list matches ("don't worry" → "dont worry").
        assert_eq!(precheck("don't worry"), PreCheck::Dismissal);
        assert_eq!(precheck("Don't worry!"), PreCheck::Dismissal);
    }

    #[test]
    fn precheck_passes_real_replies_through() {
        assert_eq!(precheck("Radio 4"), PreCheck::Continue);
        assert_eq!(
            precheck("play billie eilish on spotify"),
            PreCheck::Continue
        );
        // A command that merely CONTAINS "stop" is not a bare stop.
        assert_eq!(precheck("stop the timer please"), PreCheck::Continue);
    }

    // ---- classify: stop / dismissal short-circuit ----

    #[test]
    fn classify_stop_short_circuits_before_decider() {
        let a = classify(
            &closed(&[("radio4", "Radio 4")]),
            "stop",
            PreCheck::Stop,
            Err(DeciderError("decider should not be consulted".into())),
        );
        assert_eq!(a, FollowUpAction::Stop);
    }

    #[test]
    fn classify_dismissal_short_circuits_before_decider() {
        let a = classify(
            &closed(&[("radio4", "Radio 4")]),
            "nothing",
            PreCheck::Dismissal,
            Err(DeciderError("decider should not be consulted".into())),
        );
        assert_eq!(a, FollowUpAction::Dismiss);
    }

    // ---- classify: answer arm (9.1 / 9.2 / 9.3) ----

    #[test]
    fn classify_valid_answer_on_closed_prompt_runs_originating_skill() {
        let pending = closed(&[("radio4", "Radio 4"), ("radio6", "Radio 6 Music")]);
        let a = classify(
            &pending,
            "radio 4",
            PreCheck::Continue,
            Ok(FollowUpDecision::Answer {
                candidate_id: "radio4".into(),
            }),
        );
        assert_eq!(
            a,
            FollowUpAction::RunAnswer {
                skill: "bbc".into(),
                candidate: Candidate {
                    id: "radio4".into(),
                    label: "Radio 4".into()
                },
            }
        );
    }

    #[test]
    fn classify_answer_id_not_in_candidates_is_discarded() {
        // 9.2 anti-hallucination: decider picked an id we never offered.
        let pending = closed(&[("radio4", "Radio 4")]);
        let a = classify(
            &pending,
            "radio 7",
            PreCheck::Continue,
            Ok(FollowUpDecision::Answer {
                candidate_id: "radio7".into(),
            }),
        );
        assert_eq!(a, FollowUpAction::Discard);
    }

    #[test]
    fn classify_answer_on_open_prompt_is_discarded() {
        // 9.3: an open prompt has no candidate set; answer is invalid.
        let a = classify(
            &open(),
            "something",
            PreCheck::Continue,
            Ok(FollowUpDecision::Answer {
                candidate_id: "whatever".into(),
            }),
        );
        assert_eq!(a, FollowUpAction::Discard);
    }

    // ---- classify: command / unrelated / fail-safe ----

    #[test]
    fn classify_command_routes_raw_utterance() {
        let a = classify(
            &open(),
            "play billie eilish on spotify",
            PreCheck::Continue,
            Ok(FollowUpDecision::Command),
        );
        assert_eq!(
            a,
            FollowUpAction::RunCommand {
                utterance: "play billie eilish on spotify".into()
            }
        );
    }

    #[test]
    fn classify_unrelated_is_discarded() {
        let a = classify(
            &closed(&[("radio4", "Radio 4")]),
            "the weather is nice",
            PreCheck::Continue,
            Ok(FollowUpDecision::Unrelated),
        );
        assert_eq!(a, FollowUpAction::Discard);
    }

    #[test]
    fn classify_decider_error_fails_safe_to_discard() {
        // 10.5: decider LLM unreachable → discard, never crash, never guess.
        let a = classify(
            &closed(&[("radio4", "Radio 4")]),
            "radio 4",
            PreCheck::Continue,
            Err(DeciderError("ollama unreachable".into())),
        );
        assert_eq!(a, FollowUpAction::Discard);
    }

    // ---- command arm guardrail (9.4 / 9.5 / 9.6) ----

    #[test]
    fn command_arm_runs_only_when_picked_and_tool_produced() {
        assert_eq!(decide_command_arm(true, true), CommandArmAction::Run); // 9.4
        assert_eq!(decide_command_arm(true, false), CommandArmAction::Discard); // 9.5
        assert_eq!(decide_command_arm(false, false), CommandArmAction::Discard); // 9.6
        assert_eq!(decide_command_arm(false, true), CommandArmAction::Discard);
    }

    // ---- window/round effect ----

    #[test]
    fn window_effect_per_action() {
        assert_eq!(
            window_effect(&FollowUpAction::Stop),
            WindowEffect::CloseNoTurn
        );
        assert_eq!(
            window_effect(&FollowUpAction::Dismiss),
            WindowEffect::CloseNoTurn
        );
        assert_eq!(window_effect(&FollowUpAction::Discard), WindowEffect::Leave);
        assert_eq!(
            window_effect(&FollowUpAction::RunCommand {
                utterance: "x".into()
            }),
            WindowEffect::ResolveNewTurn
        );
        assert_eq!(
            window_effect(&FollowUpAction::RunAnswer {
                skill: "bbc".into(),
                candidate: Candidate {
                    id: "radio4".into(),
                    label: "Radio 4".into()
                }
            }),
            WindowEffect::ResolveNewTurn
        );
    }

    // ---- decider parsing (3.2) ----

    #[test]
    fn parse_decision_tokens() {
        assert_eq!(
            parse_decision("answer:radio4"),
            Some(FollowUpDecision::Answer {
                candidate_id: "radio4".into()
            })
        );
        // nvfp4 padding: a space after the colon must still parse the id.
        assert_eq!(
            parse_decision("answer: radio4"),
            Some(FollowUpDecision::Answer {
                candidate_id: "radio4".into()
            })
        );
        // hyphenated ids are preserved.
        assert_eq!(
            parse_decision("answer:radio-4"),
            Some(FollowUpDecision::Answer {
                candidate_id: "radio-4".into()
            })
        );
        assert_eq!(parse_decision("command"), Some(FollowUpDecision::Command));
        assert_eq!(
            parse_decision("unrelated"),
            Some(FollowUpDecision::Unrelated)
        );
        // nvfp4 fences output despite response_format (see memory).
        assert_eq!(
            parse_decision("```\ncommand\n```"),
            Some(FollowUpDecision::Command)
        );
        // garbage → None → fail-safe discard upstream.
        assert_eq!(parse_decision(""), None);
        assert_eq!(parse_decision("I think you should..."), None);
        assert_eq!(
            parse_decision("answer:"),
            None,
            "answer with no id is unparseable"
        );
        assert_eq!(
            parse_decision("answering your question"),
            None,
            "'answering' is not 'answer'"
        );
    }

    #[test]
    fn parse_decision_prose_does_not_false_match_command() {
        // nvfp4 explanatory prose mentioning "command"/"unrelated" must NOT
        // be promoted to a decision — anchored on the first token only.
        assert_eq!(
            parse_decision("This is not a command, just background noise."),
            None
        );
        assert_eq!(
            parse_decision("The reply seems unrelated to the question asked."),
            None
        );
        assert_eq!(
            parse_decision("I cannot tell if this is a command or unrelated."),
            None
        );
    }

    #[test]
    fn command_arm_window_effect_overrides_provisional() {
        assert_eq!(
            command_arm_window_effect(CommandArmAction::Run),
            WindowEffect::ResolveNewTurn
        );
        assert_eq!(
            command_arm_window_effect(CommandArmAction::Discard),
            WindowEffect::Leave,
            "an unroutable command must NOT consume the round"
        );
    }

    /// 9.8 decider-contract: the decision type cannot carry a tool name or
    /// extracted arguments — `Answer` holds ONLY a candidate id. This is the
    /// decider-not-extractor guarantee, enforced structurally.
    #[test]
    fn decider_decision_carries_no_tool_or_args() {
        let d = FollowUpDecision::Answer {
            candidate_id: "radio4".into(),
        };
        // The only data on the verdict is the candidate id; there is no
        // field through which a tool call or arguments could flow.
        match d {
            FollowUpDecision::Answer { candidate_id } => assert_eq!(candidate_id, "radio4"),
            _ => unreachable!(),
        }
    }

    // ---- resolve_decision: deterministic station short-circuit ----

    /// A fake decider that records how many times it was consulted, so
    /// tests can assert the deterministic station short-circuit skips it
    /// entirely rather than merely returning the right answer for the
    /// wrong reason.
    struct CountingFakeDecider {
        calls: std::sync::atomic::AtomicUsize,
        response: FollowUpDecision,
    }

    impl CountingFakeDecider {
        fn new(response: FollowUpDecision) -> Self {
            Self {
                calls: std::sync::atomic::AtomicUsize::new(0),
                response,
            }
        }

        fn call_count(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl FollowUpDecider for CountingFakeDecider {
        async fn decide(
            &self,
            _pending: &Clarification,
            _reply: &str,
        ) -> Result<FollowUpDecision, DeciderError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.response.clone())
        }
    }

    #[tokio::test]
    async fn resolve_decision_lowercase_station_reply_skips_decider() {
        // The exact medium.en transcript shape that triggered the
        // regression: lowercase, no trailing period.
        let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
        let decision = resolve_decision(&fake, &open(), "bbc radio 4", PreCheck::Continue)
            .await
            .expect("deterministic match must not error");
        assert_eq!(decision, FollowUpDecision::Command);
        assert_eq!(
            fake.call_count(),
            0,
            "decider must not be consulted for a deterministic station claim"
        );
    }

    #[tokio::test]
    async fn resolve_decision_titlecase_punctuated_station_reply_skips_decider() {
        // The base.en-shaped transcript that always worked — must keep
        // working via the SAME deterministic path, not by luck of the LLM.
        let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
        let decision = resolve_decision(&fake, &open(), "BBC Radio 4.", PreCheck::Continue)
            .await
            .expect("deterministic match must not error");
        assert_eq!(decision, FollowUpDecision::Command);
        assert_eq!(
            fake.call_count(),
            0,
            "decider must not be consulted for a deterministic station claim"
        );
    }

    #[tokio::test]
    async fn resolve_decision_generic_bbc_vocab_reply_skips_decider() {
        // provider-routing-index-probe: widening `BbcSkill::match_regex` to
        // the closed generic-BBC vocabulary ("the radio" / "the news")
        // widened `claims_live_station` too, since it's built on
        // `match_regex`. That's a deliberate, kept side effect on this
        // open-clarification path — a reply of "the news" (or "the radio")
        // now takes the SAME deterministic short-circuit a station name
        // does, rather than falling through to the Gemma decider. Pin it.
        for reply in ["the news", "the radio"] {
            let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
            let decision = resolve_decision(&fake, &open(), reply, PreCheck::Continue)
                .await
                .expect("deterministic match must not error");
            assert_eq!(decision, FollowUpDecision::Command, "for reply `{reply}`");
            assert_eq!(
                fake.call_count(),
                0,
                "decider must not be consulted for a deterministic generic-BBC-vocab claim (`{reply}`)"
            );
        }
    }

    #[tokio::test]
    async fn resolve_decision_ambiguous_reply_still_consults_decider() {
        let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
        let decision = resolve_decision(&fake, &open(), "the weather is nice", PreCheck::Continue)
            .await
            .expect("fake decider does not error");
        assert_eq!(decision, FollowUpDecision::Unrelated);
        assert_eq!(
            fake.call_count(),
            1,
            "a non-station reply must still go through the decider"
        );
    }

    #[tokio::test]
    async fn resolve_decision_station_reply_on_closed_prompt_still_consults_decider() {
        // The short-circuit is scoped to OPEN prompts (per the module doc);
        // a closed prompt's decider still gets to run its answer:<id>
        // classification even when the reply is a station name.
        let fake = CountingFakeDecider::new(FollowUpDecision::Answer {
            candidate_id: "radio4".into(),
        });
        let pending = closed(&[("radio4", "Radio 4")]);
        let decision = resolve_decision(&fake, &pending, "radio 4", PreCheck::Continue)
            .await
            .expect("fake decider does not error");
        assert_eq!(
            decision,
            FollowUpDecision::Answer {
                candidate_id: "radio4".into()
            }
        );
        assert_eq!(
            fake.call_count(),
            1,
            "closed-prompt replies must still go through the decider"
        );
    }

    #[tokio::test]
    async fn resolve_decision_stop_precheck_short_circuits_before_decider() {
        let fake = CountingFakeDecider::new(FollowUpDecision::Command);
        let _ = resolve_decision(&fake, &open(), "stop", PreCheck::Stop).await;
        assert_eq!(
            fake.call_count(),
            0,
            "PreCheck::Stop must never reach the decider"
        );
    }

    #[tokio::test]
    async fn resolve_decision_dismissal_precheck_short_circuits_before_decider() {
        let fake = CountingFakeDecider::new(FollowUpDecision::Command);
        let _ = resolve_decision(&fake, &open(), "nothing", PreCheck::Dismissal).await;
        assert_eq!(
            fake.call_count(),
            0,
            "PreCheck::Dismissal must never reach the decider"
        );
    }
}
