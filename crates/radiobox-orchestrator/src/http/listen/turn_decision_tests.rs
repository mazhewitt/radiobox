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
