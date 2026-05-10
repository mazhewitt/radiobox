//! Pure function: timer command + arguments → canned-WAV filename
//! (and Piper fallback phrase when no canned WAV applies).
//!
//! Decoupled from how timer commands arrive — the orchestrator's
//! `execute_voice_resolved_command` arms call into here regardless of
//! whether Gemma chose `start_timer` directly or some future ASR-side
//! pre-parser claimed the utterance. See `voice-timers/design.md` §
//! Decision 6 for the canned-WAV enumeration.

use std::time::Duration;

use serde_json::Value;

pub struct Ack {
    /// Pre-baked WAV filename (e.g. `"timer-set-10-minutes.wav"`), or
    /// `Value::Null` when the duration falls outside the canned set
    /// and Piper synthesis is required.
    pub canned: Value,
    /// Phrase to feed to Piper when no canned WAV applies.
    pub fallback_phrase: Option<String>,
}

pub fn ack_for_set(duration: Duration) -> Ack {
    let total_secs = duration.as_secs();
    if total_secs.is_multiple_of(60) {
        let minutes = total_secs / 60;
        if (1..=60).contains(&minutes) || matches!(minutes, 90 | 120) {
            return Ack {
                canned: Value::String(format!("timer-set-{minutes}-minutes.wav")),
                fallback_phrase: None,
            };
        }
    }
    Ack {
        canned: Value::Null,
        fallback_phrase: Some(format!("Timer set for {}", humanise_duration(duration))),
    }
}

pub fn ack_for_extend(delta: Duration) -> Ack {
    let total_secs = delta.as_secs();
    if total_secs.is_multiple_of(60) {
        let minutes = total_secs / 60;
        if (1..=30).contains(&minutes) {
            return Ack {
                canned: Value::String(format!("added-{minutes}-minutes.wav")),
                fallback_phrase: None,
            };
        }
    }
    Ack {
        canned: Value::Null,
        fallback_phrase: Some(format!("Added {}", humanise_duration(delta))),
    }
}

/// "How long left" is always Piper — the remaining duration changes
/// continuously and can't be enumerated at build time.
pub fn ack_for_query(remaining: Duration, paused: bool) -> Ack {
    let prefix = if paused { "Paused. " } else { "" };
    let phrase = if remaining.is_zero() {
        format!("{prefix}Time's up.")
    } else {
        format!("{prefix}{} remaining.", humanise_duration(remaining))
    };
    Ack {
        canned: Value::Null,
        fallback_phrase: Some(phrase),
    }
}

pub fn humanise_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    let mut parts = Vec::new();
    if hours > 0 {
        parts.push(format!(
            "{hours} {}",
            if hours == 1 { "hour" } else { "hours" }
        ));
    }
    if minutes > 0 {
        parts.push(format!(
            "{minutes} {}",
            if minutes == 1 { "minute" } else { "minutes" }
        ));
    }
    if seconds > 0 || parts.is_empty() {
        parts.push(format!(
            "{seconds} {}",
            if seconds == 1 { "second" } else { "seconds" }
        ));
    }
    parts.join(" and ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_10_minutes_uses_canned() {
        let a = ack_for_set(Duration::from_secs(600));
        assert_eq!(a.canned, "timer-set-10-minutes.wav");
        assert!(a.fallback_phrase.is_none());
    }

    #[test]
    fn set_unusual_duration_falls_back_to_piper() {
        let a = ack_for_set(Duration::from_secs(47 * 60 + 12));
        assert_eq!(a.canned, Value::Null);
        let p = a.fallback_phrase.as_deref().unwrap();
        assert!(p.starts_with("Timer set for "), "got {p}");
    }

    #[test]
    fn set_90_and_120_minutes_canned() {
        assert_eq!(
            ack_for_set(Duration::from_secs(90 * 60)).canned,
            "timer-set-90-minutes.wav"
        );
        assert_eq!(
            ack_for_set(Duration::from_secs(120 * 60)).canned,
            "timer-set-120-minutes.wav"
        );
    }

    #[test]
    fn extend_5_minutes_uses_canned() {
        let a = ack_for_extend(Duration::from_secs(300));
        assert_eq!(a.canned, "added-5-minutes.wav");
    }

    #[test]
    fn extend_unusual_falls_back() {
        let a = ack_for_extend(Duration::from_secs(45));
        assert_eq!(a.canned, Value::Null);
        assert!(a.fallback_phrase.unwrap().starts_with("Added "));
    }

    #[test]
    fn query_remaining_uses_piper() {
        let a = ack_for_query(Duration::from_secs(245), false);
        assert_eq!(a.canned, Value::Null);
        assert!(a.fallback_phrase.unwrap().contains("remaining"));
    }

    #[test]
    fn query_paused_carries_paused_prefix() {
        let a = ack_for_query(Duration::from_secs(60), true);
        assert!(a.fallback_phrase.unwrap().starts_with("Paused. "));
    }

    #[test]
    fn query_zero_says_times_up() {
        let a = ack_for_query(Duration::ZERO, false);
        assert_eq!(a.fallback_phrase.unwrap(), "Time's up.");
    }

    #[test]
    fn humanise_round_minute() {
        assert_eq!(humanise_duration(Duration::from_secs(600)), "10 minutes");
    }

    #[test]
    fn humanise_minutes_and_seconds() {
        assert_eq!(
            humanise_duration(Duration::from_secs(245)),
            "4 minutes and 5 seconds"
        );
    }

    #[test]
    fn humanise_hours_and_minutes() {
        assert_eq!(
            humanise_duration(Duration::from_secs(3660)),
            "1 hour and 1 minute"
        );
    }
}
