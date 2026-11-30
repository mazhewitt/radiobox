//! Table tests for the pure empty-transcript short-circuit decision
//! (architecture-debt-survey/05, seam 1).
use super::turn_decision::{
    decide_non_speech, decide_strip, should_reprompt, NonSpeechDecision, StripDecision,
};
use crate::wake_phrase::StripOutcome;

/// The real strip feeding the decision: the `thank you jarvis` fuzzy entry
/// (large-v3 prompt-tail glue) must strip a following command, yet leave the
/// bare sign-off "thank you, jarvis." a silent courtesy turn as before.
#[test]
fn thank_you_jarvis_strip_keeps_courtesy_and_frees_the_command() {
    // Same default as config.rs (wake_phrase.rs tests keep the same copy).
    const PATTERN: &str = r"(\b(hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+|^\s*-?\s*j\w+[,.!?\s\-]+|^\s*-?\s*now\s+this\s+is[,.!?\s\-]+";
    let decide = |raw: &str| {
        let (outcome, _) = crate::wake_phrase::strip_wakeword(raw, PATTERN);
        decide_strip("wakeword", raw, outcome)
    };
    assert_eq!(decide("thank you, jarvis."), StripDecision::CourtesyKeepRaw);
    assert_eq!(
        decide("thank you jarvis stop."),
        StripDecision::Stripped("stop.".into())
    );
}

// spec: speech-understanding/whitespace-only-post-strip-transcript-is-treated-as-empty
#[test]
fn strip_decision_table() {
    let cases: Vec<(&str, &str, StripOutcome, StripDecision)> = vec![
        (
            "wakeword",
            "hey jarvis play radio 4",
            StripOutcome::Stripped("play radio 4".into()),
            StripDecision::Stripped("play radio 4".into()),
        ),
        (
            "follow_up",
            "hey jarvis louder",
            StripOutcome::Stripped("louder".into()),
            StripDecision::Stripped("louder".into()),
        ),
        (
            "wakeword",
            "thank you, jarvis.",
            StripOutcome::StrippedEmpty,
            StripDecision::CourtesyKeepRaw,
        ),
        (
            "wakeword",
            "hey jarvis",
            StripOutcome::StrippedEmpty,
            StripDecision::ShortCircuit {
                marker: "stripped_empty",
            },
        ),
        // Courtesy rescue is wakeword-only: a follow_up courtesy still short-circuits.
        (
            "follow_up",
            "thank you, jarvis.",
            StripOutcome::StrippedEmpty,
            StripDecision::ShortCircuit {
                marker: "stripped_empty",
            },
        ),
        (
            "wakeword",
            "play radio 4",
            StripOutcome::Missed,
            StripDecision::Unstripped,
        ),
        (
            "follow_up",
            "louder",
            StripOutcome::Missed,
            StripDecision::Unstripped,
        ),
    ];
    for (source, raw, outcome, want) in cases {
        assert_eq!(
            decide_strip(source, raw, outcome),
            want,
            "{source} / {raw:?}"
        );
    }
}

#[test]
fn non_speech_decision_table() {
    assert_eq!(
        decide_non_speech("(beep)", None),
        NonSpeechDecision::ShortCircuit {
            marker: "non_speech_discarded",
            reason: None,
        }
    );
    assert_eq!(
        decide_non_speech("[music] (beep)", None),
        NonSpeechDecision::ShortCircuit {
            marker: "non_speech_discarded",
            reason: None,
        }
    );
    assert_eq!(
        decide_non_speech("(beep) play radio 4", None),
        NonSpeechDecision::Route("play radio 4".into())
    );
    assert_eq!(
        decide_non_speech("play radio 4", None),
        NonSpeechDecision::Route("play radio 4".into())
    );
    // `.scratch/bbc-resume-after-pause/04`: invented transcripts.
    const INCIDENT: &str = "the weeknd, placebo, blur, daily mix, the weeknd, placebo, blur, daily mix, the weeknd,";
    assert_eq!(
        decide_non_speech(INCIDENT, Some(1280)),
        NonSpeechDecision::ShortCircuit {
            marker: "invented_transcript_discarded",
            reason: Some("loop"),
        }
    );
    assert_eq!(
        decide_non_speech("one two three four five six seven", Some(1000)),
        NonSpeechDecision::ShortCircuit {
            marker: "invented_transcript_discarded",
            reason: Some("rate"),
        }
    );
    assert_eq!(
        decide_non_speech("one two three four five six seven", None),
        NonSpeechDecision::Route("one two three four five six seven".into())
    );
}

#[test]
fn reprompt_table() {
    assert!(should_reprompt("wakeword", "stripped_empty"));
    assert!(!should_reprompt("follow_up", "stripped_empty"));
    assert!(!should_reprompt("wakeword", "non_speech_discarded"));
    assert!(!should_reprompt("follow_up", "non_speech_discarded"));
    assert!(!should_reprompt("wakeword", "invented_transcript_discarded"));
    assert!(!should_reprompt("follow_up", "invented_transcript_discarded"));
}

// ---- Seam 2: follow-up resolution (architecture-debt-survey/05) ----

use super::turn_decision::{
    decide_follow_up_close, decide_keep_listening, decider_label, follow_up_action_label,
    FollowUpClose, KeepListening,
};
use crate::follow_up::{DeciderError, FollowUpAction, FollowUpDecision, PreCheck};
use std::time::{Duration, Instant};

#[test]
fn decider_label_table() {
    let answer = || -> Result<FollowUpDecision, DeciderError> {
        Ok(FollowUpDecision::Answer {
            candidate_id: "c1".into(),
        })
    };
    let cases: Vec<(
        PreCheck,
        Result<FollowUpDecision, DeciderError>,
        Option<&str>,
    )> = vec![
        (PreCheck::Continue, answer(), Some("answer")),
        (
            PreCheck::Continue,
            Ok(FollowUpDecision::Command),
            Some("command"),
        ),
        (
            PreCheck::Continue,
            Ok(FollowUpDecision::Unrelated),
            Some("unrelated"),
        ),
        (
            PreCheck::Continue,
            Err(DeciderError("boom".into())),
            Some("error"),
        ),
        // A pre-check short-circuit means the decider never ran: no label,
        // whatever placeholder the decision carries.
        (PreCheck::Stop, Ok(FollowUpDecision::Unrelated), None),
        (PreCheck::Dismissal, answer(), None),
        (PreCheck::Courtesy, Ok(FollowUpDecision::Command), None),
        (PreCheck::Accept, Ok(FollowUpDecision::Unrelated), None),
        (PreCheck::Ordinal(2), Err(DeciderError("x".into())), None),
    ];
    for (pre, decision, want) in cases {
        assert_eq!(
            decider_label(pre, &decision),
            want,
            "{pre:?} / {decision:?}"
        );
    }
}

#[test]
fn follow_up_action_label_table() {
    let cases: Vec<(FollowUpAction, &str)> = vec![
        (FollowUpAction::Stop, "stop"),
        (FollowUpAction::Dismiss, "dismiss"),
        (FollowUpAction::Courtesy, "courtesy"),
        (
            FollowUpAction::RunCommand {
                utterance: "play radio 4".into(),
            },
            "run_command",
        ),
        (FollowUpAction::Discard, "discard"),
    ];
    for (action, want) in cases {
        assert_eq!(follow_up_action_label(&action), want, "{action:?}");
    }
}

// spec: continued-conversation/an-explicit-dismissal-closes-the-window
// spec: continued-conversation/windows-without-a-fallback-are-unchanged
#[test]
fn follow_up_close_table() {
    // Stop > Dismiss > Courtesy close the window; each has a distinct
    // pre-close step and response label. Everything else keeps the window.
    assert_eq!(
        decide_follow_up_close(&FollowUpAction::Stop),
        Some(FollowUpClose {
            note_user_stopped: true,
            ack: None,
            outcome_attr: None,
            body_label: "stopped",
        })
    );
    assert_eq!(
        decide_follow_up_close(&FollowUpAction::Dismiss),
        Some(FollowUpClose {
            note_user_stopped: false,
            ack: Some("Okay."),
            outcome_attr: None,
            body_label: "dismissed",
        })
    );
    assert_eq!(
        decide_follow_up_close(&FollowUpAction::Courtesy),
        Some(FollowUpClose {
            note_user_stopped: false,
            ack: None,
            outcome_attr: Some("courtesy"),
            body_label: "courtesy",
        })
    );
    assert_eq!(decide_follow_up_close(&FollowUpAction::Discard), None);
    assert_eq!(
        decide_follow_up_close(&FollowUpAction::RunCommand {
            utterance: "louder".into()
        }),
        None
    );
}

#[test]
fn keep_listening_table() {
    let now = Instant::now();
    let cases: Vec<(Instant, KeepListening)> = vec![
        (
            now + Duration::from_millis(1500),
            KeepListening::Remaining(1500),
        ),
        (now + Duration::from_millis(1), KeepListening::Remaining(1)),
        // Deadline exactly now or already past: the window expired while
        // resolving — close, don't re-arm for ~0 ms.
        (now, KeepListening::Expired),
        (now - Duration::from_millis(5), KeepListening::Expired),
    ];
    for (deadline, want) in cases {
        assert_eq!(decide_keep_listening(deadline, now), want);
    }
}

// ---- Seam 3: Ok/Err shaping ------------------------------------------------

use super::turn_decision::{
    decide_no_route_response, decide_ok_plan, is_no_route_message, NoRouteResponse, OkPlan,
    OkSpeech,
};

// spec: continued-conversation/a-second-consecutive-failure-does-not-re-prompt
#[test]
fn ok_plan_table() {
    // (is_follow_up_turn, has_follow_up, has_confirmation, is_courtesy) → plan
    let plan = |opening_window, speak, outcome_attr| OkPlan {
        opening_window,
        complete_listen: !opening_window,
        speak,
        outcome_attr,
    };
    let cases: Vec<((bool, bool, bool, bool), OkPlan)> = vec![
        // Original turn requesting a follow-up: hold the window, speak the prompt.
        (
            (false, true, false, false),
            plan(true, OkSpeech::FollowUpPrompt, None),
        ),
        // The prompt replaces — never doubles — a confirmation: an opening
        // window speaks the prompt even when a confirmation is also present.
        (
            (false, true, true, false),
            plan(true, OkSpeech::FollowUpPrompt, None),
        ),
        // One-hop cap: a follow-up turn never opens a second window, so the
        // outcome's follow_up is ignored and the window completes.
        (
            (true, true, false, false),
            plan(false, OkSpeech::Nothing, None),
        ),
        (
            (true, true, true, false),
            plan(false, OkSpeech::Confirmation, None),
        ),
        // Plain confirmation.
        (
            (false, false, true, false),
            plan(false, OkSpeech::Confirmation, None),
        ),
        (
            (true, false, true, false),
            plan(false, OkSpeech::Confirmation, None),
        ),
        // Skill voiced itself.
        (
            (false, false, false, false),
            plan(false, OkSpeech::Nothing, None),
        ),
        // Courtesy is the only Ok-branch outcome attr.
        (
            (false, false, false, true),
            plan(false, OkSpeech::Nothing, Some("courtesy")),
        ),
        (
            (true, false, false, true),
            plan(false, OkSpeech::Nothing, Some("courtesy")),
        ),
    ];
    for ((fu_turn, has_fu, has_conf, courtesy), want) in cases {
        assert_eq!(
            decide_ok_plan(fu_turn, has_fu, has_conf, courtesy),
            want,
            "fu_turn={fu_turn} has_fu={has_fu} has_conf={has_conf} courtesy={courtesy}"
        );
    }
}

// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/the-shopping-item-question-may-follow-a-follow-up-turn
#[test]
fn only_the_shopping_item_question_is_exempt_from_the_one_hop_cap() {
    use super::turn_decision::one_hop_capped;
    use crate::conversation::ClarificationKind as K;
    // A follow-up turn's own window is capped...
    for kind in [K::WhichStation, K::WhichProgramme, K::PickFrom, K::RepeatThat, K::Continuation] {
        assert!(one_hop_capped(true, Some(kind)), "{kind:?}");
    }
    // ...except the shopping item question: its reply never asks again.
    assert!(!one_hop_capped(true, Some(K::ShoppingItem)));
    // An original turn is never capped.
    assert!(!one_hop_capped(false, Some(K::PickFrom)));
    assert!(!one_hop_capped(false, None));
    assert!(one_hop_capped(true, None));
}

#[test]
fn no_route_message_table() {
    let cases = [
        ("model did not pick any tool — it replied with prose", true),
        ("Model DID NOT PICK ANY TOOL", true),
        ("resolver unreachable", false),
        ("did not pick a tool", false),
        ("", false),
    ];
    for (msg, want) in cases {
        assert_eq!(is_no_route_message(msg), want, "{msg:?}");
    }
}

#[test]
fn no_route_response_table() {
    // (existing skill-voiced tts present, should_speak) → response
    let cases = [
        ((true, true), NoRouteResponse::SkillVoiced),
        ((true, false), NoRouteResponse::SkillVoiced),
        ((false, true), NoRouteResponse::Teaching),
        ((false, false), NoRouteResponse::Silent),
    ];
    for ((existing, speak), want) in cases {
        assert_eq!(decide_no_route_response(existing, speak), want);
    }
    assert_eq!(NoRouteResponse::SkillVoiced.label(), "skill_voiced");
    assert_eq!(NoRouteResponse::Teaching.label(), "teaching");
    assert_eq!(NoRouteResponse::Silent.label(), "silent");
}

// ---- Seam 4: trailing bookkeeping per turn ending --------------------------

use super::turn_decision::{turn_ending, EndListen, TurnEnding, TurnEndingKind};
use crate::activations::Outcome;
use crate::conversation::TurnOutcome;

#[test]
fn turn_ending_table() {
    let cases = [
        // Wake-phrase-only on a wake turn: hold the window for the re-prompt.
        (
            TurnEndingKind::EmptyShortCircuit { reprompt: true },
            TurnEnding { end_listen: EndListen::Deferred, mark: None, activation: Outcome::Success },
        ),
        (
            TurnEndingKind::EmptyShortCircuit { reprompt: false },
            TurnEnding { end_listen: EndListen::WithToken, mark: None, activation: Outcome::Success },
        ),
        (
            TurnEndingKind::ValidationFailure,
            TurnEnding { end_listen: EndListen::ByErrorFinalizer, mark: None, activation: Outcome::Error },
        ),
        (
            TurnEndingKind::AsrUnavailable,
            TurnEnding { end_listen: EndListen::WithToken, mark: None, activation: Outcome::Error },
        ),
        // Coalesced: the in-flight turn owns the window — never complete here.
        (
            TurnEndingKind::Coalesced,
            TurnEnding { end_listen: EndListen::Deferred, mark: None, activation: Outcome::Success },
        ),
        (
            TurnEndingKind::Ok { complete_listen: true, activation: Outcome::Success },
            TurnEnding {
                end_listen: EndListen::WithToken,
                mark: Some(TurnOutcome::Resolved),
                activation: Outcome::Success,
            },
        ),
        // Opening a follow-up window holds the listen window (duck-hold).
        (
            TurnEndingKind::Ok { complete_listen: false, activation: Outcome::Refused },
            TurnEnding {
                end_listen: EndListen::Deferred,
                mark: Some(TurnOutcome::Resolved),
                activation: Outcome::Refused,
            },
        ),
        // A truncated command held for its continuation: the window (and
        // duck) stays held for the follow-up capture
        // (`.scratch/satellite-post-wake-endpointing/02`).
        (
            TurnEndingKind::ContinuationHeld { opened: true },
            TurnEnding {
                end_listen: EndListen::Deferred,
                mark: Some(TurnOutcome::Resolved),
                activation: Outcome::Success,
            },
        ),
        // Superseded by a newer wake while resolving: prefix dropped, window ends.
        (
            TurnEndingKind::ContinuationHeld { opened: false },
            TurnEnding {
                end_listen: EndListen::WithToken,
                mark: Some(TurnOutcome::Resolved),
                activation: Outcome::Success,
            },
        ),
        (
            TurnEndingKind::NoRoute,
            TurnEnding {
                end_listen: EndListen::WithToken,
                mark: Some(TurnOutcome::Resolved),
                activation: Outcome::Refused,
            },
        ),
        (
            TurnEndingKind::Error,
            TurnEnding {
                end_listen: EndListen::ByErrorFinalizer,
                mark: Some(TurnOutcome::Failed),
                activation: Outcome::Error,
            },
        ),
    ];
    for (kind, want) in cases {
        assert_eq!(turn_ending(kind), want, "{kind:?}");
    }
}
