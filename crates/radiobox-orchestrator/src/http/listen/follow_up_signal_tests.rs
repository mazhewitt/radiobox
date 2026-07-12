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
