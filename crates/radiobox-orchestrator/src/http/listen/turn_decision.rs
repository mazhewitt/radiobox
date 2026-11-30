//! Pure turn-policy decisions for `/listen` (facts in → action out),
//! mirroring the satellite's `turn_policy.py`. `post_listen` enacts what
//! these return (logging, the late-boop short-circuit, routing); nothing
//! here performs I/O.
//!
//! Seam 1 (`.scratch/architecture-debt-survey/05`): the empty-transcript /
//! non-speech / courtesy short-circuit decision. Seam 2: follow-up
//! resolution. Seam 3: Ok/Err shaping of the routed outcome. Seam 4: the
//! trailing bookkeeping each turn ending does ([`turn_ending`]).
use crate::wake_phrase::StripOutcome;

/// `recv_span` attribute + log marker for a wake-phrase-only transcript.
pub(super) const STRIPPED_EMPTY: &str = "stripped_empty";
/// `recv_span` attribute + log marker for a non-speech-only transcript.
pub(super) const NON_SPEECH_DISCARDED: &str = "non_speech_discarded";
/// `recv_span` attribute + log marker for an ASR-invented transcript
/// (repetition loop / impossible speech rate,
/// `.scratch/bbc-resume-after-pause/04`).
pub(super) const INVENTED_TRANSCRIPT_DISCARDED: &str = "invented_transcript_discarded";

/// What to do with the transcript after the wake-phrase strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StripDecision {
    /// A prefix was stripped; route the remainder.
    Stripped(String),
    /// Wake-phrase-only by the strip rule, but the raw transcript is a
    /// courtesy sign-off on a wake turn ("thank you, jarvis."): route the
    /// RAW transcript so the courtesy pre-claim ends the turn silently
    /// (`.scratch/archive/courtesy-wake-only-strip/01`).
    CourtesyKeepRaw,
    /// Nothing dispatchable remains: short-circuit to the late-boop.
    ShortCircuit { marker: &'static str },
    /// The strip regex did not match; route the transcript unstripped.
    Unstripped,
}

pub(super) fn decide_strip(
    source: &str,
    raw_transcript: &str,
    outcome: StripOutcome,
) -> StripDecision {
    match outcome {
        StripOutcome::Stripped(t) => StripDecision::Stripped(t),
        StripOutcome::StrippedEmpty
            if source == "wakeword" && crate::courtesy::is_courtesy_phrase(raw_transcript) =>
        {
            StripDecision::CourtesyKeepRaw
        }
        StripOutcome::StrippedEmpty => StripDecision::ShortCircuit {
            marker: STRIPPED_EMPTY,
        },
        StripOutcome::Missed => StripDecision::Unstripped,
    }
}

/// What to do with the (possibly stripped) transcript after non-speech
/// annotations are scrubbed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NonSpeechDecision {
    /// Only non-speech annotations ("(beep)") — usually the box hearing
    /// its own boop. Short-circuit under a distinct marker.
    /// An invented transcript also lands here, with `reason` = the
    /// [`crate::non_speech::Reason`] label (`None` for non-speech).
    ShortCircuit {
        marker: &'static str,
        reason: Option<&'static str>,
    },
    /// Route this scrubbed text.
    Route(String),
}

/// `audio_ms` is the whole capture duration (`None` = unknown: the
/// invented-transcript rate check is skipped, the loop check still runs).
pub(super) fn decide_non_speech(final_text: &str, audio_ms: Option<u32>) -> NonSpeechDecision {
    match crate::non_speech::scrub(final_text) {
        crate::non_speech::Scrubbed::Empty => NonSpeechDecision::ShortCircuit {
            marker: NON_SPEECH_DISCARDED,
            reason: None,
        },
        crate::non_speech::Scrubbed::Kept(routed_text) => {
            match crate::non_speech::looks_invented(&routed_text, audio_ms) {
                Some(reason) => NonSpeechDecision::ShortCircuit {
                    marker: INVENTED_TRANSCRIPT_DISCARDED,
                    reason: Some(reason.label()),
                },
                None => NonSpeechDecision::Route(routed_text),
            }
        }
    }
}

/// Whether an empty-transcript short-circuit should RE-PROMPT — hold the
/// listen window open and ask the satellite to run its after-boop capture
/// window — rather than end the turn at the boop.
///
/// True only for a WAKE turn whose transcript was the wake phrase ALONE.
/// There, a human demonstrably spoke to the box (window 1 dispatched on the
/// wake word's own trailing decay, `.scratch/archive/boop-then-nothing-listens/01`)
/// and simply hasn't said the command yet, so the boop's "go ahead, I'm
/// listening" promise must be honoured. The other two cases must NOT:
///
/// - `source=follow_up` is one hop by contract — a capture taken inside a
///   window never chains another window.
/// - a non-speech-only transcript ("(beep)") is usually the box hearing its
///   OWN boop, so re-prompting would loop boop → "(beep)" → boop.
pub(super) fn should_reprompt(source: &str, marker: &str) -> bool {
    source == "wakeword" && marker == STRIPPED_EMPTY
}

// ---- Seam 2: follow-up resolution ----------------------------------------

use crate::follow_up::{DeciderError, FollowUpAction, FollowUpDecision, PreCheck};
use std::time::Instant;

/// The decider's raw verdict, recorded BEFORE `classify` folds it into an
/// action. `unrelated` and `command` both resolve to the class-2 command
/// arm now (`.scratch/archive/follow-up-window-real-command-discarded/01`), so
/// without this the false-wake/cross-talk analytics could not tell a
/// mislabelled real command from one the decider recognised. Only
/// meaningful when the decider actually ran (a pre-check short-circuit
/// makes `resolve_decision` return a placeholder) — `None` otherwise.
pub(super) fn decider_label(
    pre: PreCheck,
    decision: &Result<FollowUpDecision, DeciderError>,
) -> Option<&'static str> {
    if pre == PreCheck::Continue {
        Some(match decision {
            Ok(FollowUpDecision::Answer { .. }) => "answer",
            Ok(FollowUpDecision::Command) => "command",
            Ok(FollowUpDecision::Unrelated) => "unrelated",
            Err(_) => "error",
        })
    } else {
        None
    }
}

/// Short diagnostic label for a resolved [`FollowUpAction`].
pub(super) fn follow_up_action_label(action: &FollowUpAction) -> &'static str {
    use FollowUpAction::*;
    match action {
        Stop => "stop",
        Dismiss => "dismiss",
        Courtesy => "courtesy",
        RunAnswer { .. } => "run_answer",
        RunCommand { .. } => "run_command",
        Discard => "discard",
    }
}

/// How a window-closing follow-up action (stop / dismissal / courtesy) is
/// enacted: an optional pre-close step, then `close_follow_up` +
/// `complete`, then respond `{"follow_up": body_label}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FollowUpClose {
    /// Stop: the ducked prior playback stays stopped (UserStopped ⇒
    /// `complete` skips the resume). NOT a dismissal — playback is killed.
    pub note_user_stopped: bool,
    /// Dismissal: brief ack so the user knows they were heard (distinct
    /// from a silent timeout). A courtesy says NOTHING — the ack would talk
    /// over the sign-off (`.scratch/archive/courtesy-phrase-turns/01`).
    pub ack: Option<&'static str>,
    /// `recv_span` `outcome` attribute, if any.
    pub outcome_attr: Option<&'static str>,
    pub body_label: &'static str,
}

/// `Some` for the actions that close the window without running a turn;
/// `None` for discard (keep listening) and the RUN classes.
pub(super) fn decide_follow_up_close(action: &FollowUpAction) -> Option<FollowUpClose> {
    match action {
        FollowUpAction::Stop => Some(FollowUpClose {
            note_user_stopped: true,
            ack: None,
            outcome_attr: None,
            body_label: "stopped",
        }),
        FollowUpAction::Dismiss => Some(FollowUpClose {
            note_user_stopped: false,
            ack: Some("Okay."),
            outcome_attr: None,
            body_label: "dismissed",
        }),
        FollowUpAction::Courtesy => Some(FollowUpClose {
            note_user_stopped: false,
            ack: None,
            outcome_attr: Some("courtesy"),
            body_label: "courtesy",
        }),
        FollowUpAction::Discard
        | FollowUpAction::RunAnswer { .. }
        | FollowUpAction::RunCommand { .. } => None,
    }
}

/// A discarded follow-up capture keeps the window open for the REMAINING
/// time — unless the deadline already passed while resolving, in which case
/// the window must close rather than re-arm the satellite for ~0 ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeepListening {
    Expired,
    Remaining(u64),
}

pub(super) fn decide_keep_listening(deadline: Instant, now: Instant) -> KeepListening {
    if deadline <= now {
        KeepListening::Expired
    } else {
        KeepListening::Remaining((deadline - now).as_millis() as u64)
    }
}

// ---- Seam 3: routing outcome shaping (Ok / Err) ----------------------------
//
// The routing choice itself stays inline in `post_listen`: a follow-up RUN
// route is used as-is, otherwise the only pure part is `turn_epoch > 0`
// gating `try_coalesce` / `begin_resolving` — extracting that would add
// nothing but a tautological test.

/// What the Ok branch speaks after (optionally) completing the listen window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OkSpeech {
    /// The follow-up's `clarification.prompt_spoken` (opening a window).
    FollowUpPrompt,
    /// The skill's structured confirmation.
    Confirmation,
    /// Nothing — the skill voiced itself (or stays silent), or its follow-up
    /// was suppressed by the one-hop cap (the prompt is dropped).
    Nothing,
}

/// How a successful route is enacted. The driver's order is fixed:
/// `complete` (if `complete_listen`) → speech → `open_follow_up` (if
/// `opening_window`) → `mark_turn_outcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OkPlan {
    /// One-hop cap (3.6): open a window only on an ORIGINAL turn whose
    /// outcome requested one.
    pub opening_window: bool,
    /// End the listen window now — never while opening a follow-up window
    /// (Group 5.1 duck-hold).
    pub complete_listen: bool,
    pub speak: OkSpeech,
    /// `recv_span` `outcome` attribute: only a courtesy turn is stamped.
    pub outcome_attr: Option<&'static str>,
}

pub(super) fn decide_ok_plan(
    is_follow_up_turn: bool,
    has_follow_up: bool,
    has_confirmation: bool,
    is_courtesy: bool,
) -> OkPlan {
    let opening_window = !is_follow_up_turn && has_follow_up;
    let speak = if opening_window {
        OkSpeech::FollowUpPrompt
    } else if has_confirmation {
        OkSpeech::Confirmation
    } else {
        OkSpeech::Nothing
    };
    OkPlan {
        opening_window,
        complete_listen: !opening_window,
        speak,
        outcome_attr: is_courtesy.then_some(crate::skills::courtesy::COURTESY_TOOL),
    }
}

/// Whether the one-hop cap (3.6) suppresses the window this outcome asks for.
/// A follow-up turn opens no further window — except the shopping item
/// question (`shopping-item-check-ask-again`): its reply never asks again, so
/// the chain stays bounded, and a shopping add that itself arrived through a
/// window (a continuation join, a picker-routed reply) is still a first
/// attempt that must be able to ask.
pub(super) fn one_hop_capped(
    is_follow_up_turn: bool,
    kind: Option<crate::conversation::ClarificationKind>,
) -> bool {
    is_follow_up_turn && kind != Some(crate::conversation::ClarificationKind::ShoppingItem)
}

/// No-route = the LLM aggregator picked no tool (its failure message carries
/// the "did not pick any tool" marker, case-insensitive).
pub(super) fn is_no_route_message(message: &str) -> bool {
    message.to_lowercase().contains("did not pick any tool")
}

/// How a no-route turn responds; `label()` is the `no_route_response` attr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoRouteResponse {
    /// A lower layer already voiced its own wording; don't speak over it.
    SkillVoiced,
    /// Speak the capability-teaching backstop.
    Teaching,
    /// Stay silent (weak wake / speaking disabled).
    Silent,
}

impl NoRouteResponse {
    pub(super) fn label(self) -> &'static str {
        match self {
            NoRouteResponse::SkillVoiced => "skill_voiced",
            NoRouteResponse::Teaching => "teaching",
            NoRouteResponse::Silent => "silent",
        }
    }
}

pub(super) fn decide_no_route_response(
    has_existing_error_tts: bool,
    should_speak: bool,
) -> NoRouteResponse {
    if has_existing_error_tts {
        NoRouteResponse::SkillVoiced
    } else if should_speak {
        NoRouteResponse::Teaching
    } else {
        NoRouteResponse::Silent
    }
}

// ---- Seam 4: trailing bookkeeping per turn ending ------------------------

use crate::activations::Outcome;
use crate::conversation::TurnOutcome;

/// How a `/listen` turn ended — the facts [`turn_ending`] needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TurnEndingKind {
    /// Wake-phrase-only / non-speech-only transcript (late-boop).
    EmptyShortCircuit { reprompt: bool },
    /// Pre-router multipart validation failure.
    ValidationFailure,
    /// ASR unreachable (`AsrOutcome::ServeError`).
    AsrUnavailable,
    /// Re-ask coalesced into a still-resolving turn.
    Coalesced,
    /// Routed Ok. `complete_listen` is seam 3's `OkPlan.complete_listen`;
    /// `activation` is `outcome_for_listen` of the result.
    Ok {
        complete_listen: bool,
        activation: Outcome,
    },
    /// A truncated command held for its continuation window
    /// (`.scratch/satellite-post-wake-endpointing/02`); `opened` is false
    /// when a newer wake superseded the turn and the prefix was dropped.
    ContinuationHeld { opened: bool },
    /// The aggregator picked no tool (graceful non-event).
    NoRoute,
    /// A real routed failure.
    Error,
}

/// How the listen window ends at this ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EndListen {
    /// `complete(listen_token)`: the turn ends the window it was opened
    /// under, and only that one. A turn a newer wake superseded (a barge-in
    /// over its spoken reply) must not end the newer window, nor resume the
    /// playback that window ducked.
    WithToken,
    /// `finalize_listen_error` does the `complete(listen_token)` itself.
    ByErrorFinalizer,
    /// Not ended here: a re-prompt / follow-up window holds it, or a
    /// coalesced turn's in-flight owner (or the watchdog) ends it.
    Deferred,
}

/// The trailing bookkeeping for one ending. The driver enacts it at each
/// site in that site's existing order — the ordering relative to
/// `recv_span.end`, speech and the error finalizer differs per ending and
/// stays inline in `post_listen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TurnEnding {
    pub end_listen: EndListen,
    /// `mark_turn_outcome` (only for turns that reached the router).
    pub mark: Option<TurnOutcome>,
    /// The activation's `Outcome`.
    pub activation: Outcome,
}

pub(super) fn turn_ending(kind: TurnEndingKind) -> TurnEnding {
    let (end_listen, mark, activation) = match kind {
        TurnEndingKind::EmptyShortCircuit { reprompt: true } => {
            (EndListen::Deferred, None, Outcome::Success)
        }
        TurnEndingKind::EmptyShortCircuit { reprompt: false } => {
            (EndListen::WithToken, None, Outcome::Success)
        }
        TurnEndingKind::ValidationFailure => (EndListen::ByErrorFinalizer, None, Outcome::Error),
        TurnEndingKind::AsrUnavailable => (EndListen::WithToken, None, Outcome::Error),
        TurnEndingKind::Coalesced => (EndListen::Deferred, None, Outcome::Success),
        TurnEndingKind::Ok {
            complete_listen,
            activation,
        } => (
            if complete_listen {
                EndListen::WithToken
            } else {
                EndListen::Deferred
            },
            Some(TurnOutcome::Resolved),
            activation,
        ),
        TurnEndingKind::ContinuationHeld { opened } => (
            if opened {
                EndListen::Deferred
            } else {
                EndListen::WithToken
            },
            Some(TurnOutcome::Resolved),
            Outcome::Success,
        ),
        TurnEndingKind::NoRoute => (
            EndListen::WithToken,
            Some(TurnOutcome::Resolved),
            Outcome::Refused,
        ),
        TurnEndingKind::Error => (
            EndListen::ByErrorFinalizer,
            Some(TurnOutcome::Failed),
            Outcome::Error,
        ),
    };
    TurnEnding {
        end_listen,
        mark,
        activation,
    }
}
