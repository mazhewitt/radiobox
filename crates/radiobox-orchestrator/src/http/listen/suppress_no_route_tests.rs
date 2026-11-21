//! `audible-no-route-feedback`: the wakeword no-route apology fires only
//! on a confident-enough wake. This locks the `source × wake_confidence ×
//! threshold → suppress?` table for `suppress_wakeword_no_toolcall_error`.
//! `true` = stay silent; `false` = speak the apology.
use super::*;
use radiobox_voice::{SkillFailure, SkillFailureKind};

const THRESHOLD: f32 = 0.80;

/// A `NoToolCall` failure carries the "did not pick any tool" marker.
fn no_toolcall_failure() -> SkillFailure {
    SkillFailure::new(
        SkillFailureKind::Internal,
        "model did not pick any tool — it replied with prose".to_string(),
    )
}

/// A genuine error (e.g. resolver down) without the no-route marker.
fn other_failure() -> SkillFailure {
    SkillFailure::new(
        SkillFailureKind::ResolverUnreachable,
        "resolver unreachable".to_string(),
    )
}

#[test]
fn confident_wakeword_miss_speaks() {
    // 0.92 ≥ 0.80 → not suppressed → speaks.
    assert!(!suppress_wakeword_no_toolcall_error(
        "wakeword",
        &no_toolcall_failure(),
        Some(0.92),
        THRESHOLD,
    ));
}

#[test]
fn low_confidence_wakeword_miss_stays_silent() {
    // 0.55 < 0.80 → suppressed → silent.
    assert!(suppress_wakeword_no_toolcall_error(
        "wakeword",
        &no_toolcall_failure(),
        Some(0.55),
        THRESHOLD,
    ));
}

// spec: speech-understanding/missing-wake-confidence-fails-open
#[test]
fn missing_confidence_fails_open() {
    // None → not suppressed → speaks (fail-open).
    assert!(!suppress_wakeword_no_toolcall_error(
        "wakeword",
        &no_toolcall_failure(),
        None,
        THRESHOLD,
    ));
}

// spec: speech-understanding/non-wakeword-source-always-speaks
#[test]
fn non_wakeword_source_always_speaks() {
    // Even a tiny confidence on a non-wakeword source speaks.
    assert!(!suppress_wakeword_no_toolcall_error(
        "cli",
        &no_toolcall_failure(),
        Some(0.01),
        THRESHOLD,
    ));
}

#[test]
fn threshold_boundary_equal_speaks() {
    // `< threshold` suppresses, so `== threshold` speaks.
    assert!(!suppress_wakeword_no_toolcall_error(
        "wakeword",
        &no_toolcall_failure(),
        Some(0.80),
        THRESHOLD,
    ));
}

#[test]
fn threshold_boundary_just_below_suppresses() {
    assert!(suppress_wakeword_no_toolcall_error(
        "wakeword",
        &no_toolcall_failure(),
        Some(0.79),
        THRESHOLD,
    ));
}

#[test]
fn non_default_threshold_suppresses_normally_confident_wake() {
    // Spec scenario "Threshold is env-tunable": a 0.95 threshold suppresses
    // a 0.90 wake that would have spoken under the 0.80 default.
    assert!(suppress_wakeword_no_toolcall_error(
        "wakeword",
        &no_toolcall_failure(),
        Some(0.90),
        0.95,
    ));
}

#[test]
fn non_no_route_failure_never_suppressed() {
    // Real errors (no "did not pick any tool" marker) always speak, even on
    // a low-confidence wakeword turn.
    assert!(!suppress_wakeword_no_toolcall_error(
        "wakeword",
        &other_failure(),
        Some(0.10),
        THRESHOLD,
    ));
}
