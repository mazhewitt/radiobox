//! Group 2.3 seam: the `Ok(outcome)` branch attaches the satellite
//! re-arm signal to the result envelope when (and only when) a skill
//! returned `follow_up: Some(..)`. The full skill→router→open-window
//! integration is exercised by the BBC consumer (Group 6.3) and the
//! routing/state matrix (Group 9, on the Group 8 seam); this locks the
//! pure response-shaping seam.
use super::*;

#[test]
fn signal_flattens_into_an_object_result() {
    let mut result = json!({ "played": "radio4" });
    attach_follow_up_signal(&mut result, 10_000);
    assert_eq!(
        result["played"],
        json!("radio4"),
        "existing fields preserved"
    );
    assert_eq!(result["expecting_followup"], json!(true));
    assert_eq!(result["followup_window_ms"], json!(10_000));
}

#[test]
fn signal_wraps_a_non_object_result() {
    let mut result = json!("a bare string");
    attach_follow_up_signal(&mut result, 8_000);
    assert_eq!(result["value"], json!("a bare string"));
    assert_eq!(result["expecting_followup"], json!(true));
    assert_eq!(result["followup_window_ms"], json!(8_000));
}

#[test]
fn signal_coexists_with_a_tts_diagnostic_on_a_wrapped_result() {
    // Combined shape: a non-object skill result, then a TTS diagnostic
    // attach (which wraps under `value` + adds `tts`), then the follow-up
    // signal. All four keys must coexist — no collision.
    use crate::tts::TtsDiagnostic;
    let mut result = json!("bare");
    attach_tts_diagnostic(&mut result, Some(TtsDiagnostic::skipped_superseded()));
    attach_follow_up_signal(&mut result, 5_000);
    assert_eq!(result["value"], json!("bare"));
    assert!(result.get("tts").is_some(), "tts diagnostic preserved");
    assert_eq!(result["expecting_followup"], json!(true));
    assert_eq!(result["followup_window_ms"], json!(5_000));
}

/// Seam 4 pins the Ok branch's activation outcome at `turn_ending` time,
/// BEFORE speech / `open_follow_up` mutate the result. That is only
/// equivalent if neither mutator can change what `outcome_for_listen` reads.
#[test]
fn ok_mutators_do_not_change_the_activation_outcome() {
    let tts = crate::tts::TtsDiagnostic {
        attempted: true,
        success: true,
        duration_ms: Some(12),
        audio_out: None,
        voice: None,
        chars: Some(5),
        error: None,
    };
    for input in [
        json!({ "played": "radio4" }),
        json!({ "state": "fallback_template" }),
        json!("a bare string"),
    ] {
        let before = outcome_for_listen(StatusCode::OK, &input);
        let mut after = input.clone();
        attach_tts_diagnostic(&mut after, Some(tts.clone()));
        attach_follow_up_signal(&mut after, 10_000);
        assert_eq!(
            outcome_for_listen(StatusCode::OK, &after),
            before,
            "{input:?} → {after:?}"
        );
    }
    assert_eq!(
        outcome_for_listen(StatusCode::OK, &json!({ "state": "fallback_template" })),
        crate::activations::Outcome::Refused
    );
}
