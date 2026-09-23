//! Table tests for the pure empty-transcript short-circuit decision
//! (architecture-debt-survey/05, seam 1).
use super::turn_decision::{
    decide_non_speech, decide_strip, should_reprompt, NonSpeechDecision, StripDecision,
};
use crate::wake_phrase::StripOutcome;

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
        decide_non_speech("(beep)"),
        NonSpeechDecision::ShortCircuit {
            marker: "non_speech_discarded"
        }
    );
    assert_eq!(
        decide_non_speech("[music] (beep)"),
        NonSpeechDecision::ShortCircuit {
            marker: "non_speech_discarded"
        }
    );
    assert_eq!(
        decide_non_speech("(beep) play radio 4"),
        NonSpeechDecision::Route("play radio 4".into())
    );
    assert_eq!(
        decide_non_speech("play radio 4"),
        NonSpeechDecision::Route("play radio 4".into())
    );
}

#[test]
fn reprompt_table() {
    assert!(should_reprompt("wakeword", "stripped_empty"));
    assert!(!should_reprompt("follow_up", "stripped_empty"));
    assert!(!should_reprompt("wakeword", "non_speech_discarded"));
    assert!(!should_reprompt("follow_up", "non_speech_discarded"));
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
