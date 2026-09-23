//! Pure turn-policy decisions for `/listen` (facts in → action out),
//! mirroring the satellite's `turn_policy.py`. `post_listen` enacts what
//! these return (logging, the late-boop short-circuit, routing); nothing
//! here performs I/O.
//!
//! Seam 1 (`.scratch/architecture-debt-survey/05`): the empty-transcript /
//! non-speech / courtesy short-circuit decision.
use crate::wake_phrase::StripOutcome;

/// `recv_span` attribute + log marker for a wake-phrase-only transcript.
pub(super) const STRIPPED_EMPTY: &str = "stripped_empty";
/// `recv_span` attribute + log marker for a non-speech-only transcript.
pub(super) const NON_SPEECH_DISCARDED: &str = "non_speech_discarded";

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
    ShortCircuit { marker: &'static str },
    /// Route this scrubbed text.
    Route(String),
}

pub(super) fn decide_non_speech(final_text: &str) -> NonSpeechDecision {
    match crate::non_speech::scrub(final_text) {
        crate::non_speech::Scrubbed::Empty => NonSpeechDecision::ShortCircuit {
            marker: NON_SPEECH_DISCARDED,
        },
        crate::non_speech::Scrubbed::Kept(routed_text) => NonSpeechDecision::Route(routed_text),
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
