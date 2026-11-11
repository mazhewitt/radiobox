//! Pure function: timer command + arguments → the confirmation to speak.
//!
//! A timer ack is either a **pre-baked canned WAV** (dispatched satellite-side
//! via `/play-canned/<id>`) carrying the Piper phrase to fall back on if the
//! WAV is missing, or a **Piper-only phrase** when the value falls outside the
//! canned set (unusual durations, "how long left"). The orchestrator routes
//! every timer ack through the one confirmation seam
//! ([`crate::confirmation::dispatch_confirmation_hinted`]) — the same
//! canned-vs-Piper / supersede-gating / span machinery every other skill uses.
//!
//! Canned ids here are the **bare manifest ids** (no `.wav` suffix), matching
//! `sounds/canned/manifest.toml`. [`all_timer_canned_ids`] enumerates every id
//! this module (and stop-everything) can emit; the manifest-drift test in
//! [`crate::canned_lookup`] asserts each exists in the manifest, so a deleted
//! or mistyped WAV is caught at build time.
//!
//! Decoupled from how timer commands arrive — the timer skill's dispatch arms
//! call into here regardless of whether Gemma chose `start_timer` directly or
//! a regex claimed the utterance. See `voice-timers/design.md` § Decision 6
//! for the canned-WAV enumeration.

use std::time::Duration;

use radiobox_voice::skill::Confirmation;

/// The confirmation a timer command produces.
pub enum Ack {
    /// Pre-baked canned WAV, referenced by its bare manifest id (e.g.
    /// `"timer-set-10-minutes"`). `phrase` is spoken via Piper only if the
    /// satellite reports the WAV missing (404/503) — the confirmation seam
    /// owns that fallback ladder.
    Canned { id: String, phrase: String },
    /// No canned WAV applies (unusual duration, live remaining time) —
    /// synthesise `phrase` via Piper.
    Speak(String),
}

impl Ack {
    /// Convert into the router-facing [`Confirmation`]. A canned ack carries
    /// its id as `canned_id_hint`; a spoken ack has no hint and always goes
    /// through Piper.
    pub fn into_confirmation(self) -> Confirmation {
        match self {
            Ack::Canned { id, phrase } => Confirmation::with_canned(phrase, id),
            Ack::Speak(phrase) => Confirmation::text(phrase),
        }
    }
}

/// Announce+undo confirmation for a timer armed from a low-trust
/// extraction — `salvaged-state-change-announce-undo`.
///
/// The state change still executes (the timer is armed exactly as
/// [`ack_for_set`] would leave it); only the spoken confirmation differs.
/// Per the voice-reliability programme rule ("unsure ... never [arms] a
/// state-changing action [silently]"), a call recovered via
/// `tool_call.salvaged` (prose-salvage today, other retry/fallback paths
/// later) must be audibly announced with an undo affordance rather than
/// the normal canned ack — see the F4 incident (2026-07-24: "forward
/// wine, 25 minutes." silently armed a 25-minute timer at 0.9997 picker
/// confidence). "say cancel to undo" rides the EXISTING `cancel_timer`
/// path — no new undo machinery. Always Piper (no canned WAV exists, or
/// should exist, for this wording — it must stay distinguishable from
/// the trusted-path ack).
pub fn ack_for_set_salvaged(duration: Duration) -> Ack {
    Ack::Speak(format!(
        "Started a timer for {} — say cancel to undo.",
        humanise_duration(duration)
    ))
}

pub fn ack_for_set(duration: Duration) -> Ack {
    let total_secs = duration.as_secs();
    if total_secs.is_multiple_of(60) {
        let minutes = total_secs / 60;
        if (1..=60).contains(&minutes) || matches!(minutes, 90 | 120) {
            return Ack::Canned {
                id: format!("timer-set-{minutes}-minutes"),
                phrase: format!("Timer set for {}", humanise_duration(duration)),
            };
        }
    }
    Ack::Speak(format!("Timer set for {}", humanise_duration(duration)))
}

pub fn ack_for_extend(delta: Duration) -> Ack {
    let total_secs = delta.as_secs();
    if total_secs.is_multiple_of(60) {
        let minutes = total_secs / 60;
        if (1..=30).contains(&minutes) {
            return Ack::Canned {
                id: format!("added-{minutes}-minutes"),
                phrase: format!("Added {}", humanise_duration(delta)),
            };
        }
    }
    Ack::Speak(format!("Added {}", humanise_duration(delta)))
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
    Ack::Speak(phrase)
}

/// Fixed timer-ack: "Timer cancelled." — a running timer was cleared (or a
/// firing chime silenced).
pub fn ack_cancelled() -> Ack {
    Ack::Canned {
        id: "timer-cancelled".to_string(),
        phrase: "Timer cancelled.".to_string(),
    }
}

/// Fixed timer-ack: "Timer paused."
pub fn ack_paused() -> Ack {
    Ack::Canned {
        id: "timer-paused".to_string(),
        phrase: "Timer paused.".to_string(),
    }
}

/// Fixed timer-ack: "Timer resumed."
pub fn ack_resumed() -> Ack {
    Ack::Canned {
        id: "timer-resumed".to_string(),
        phrase: "Timer resumed.".to_string(),
    }
}

/// Fixed timer-ack: "No timer running." — a cancel/pause/resume/extend that
/// found nothing to act on.
pub fn ack_no_timer() -> Ack {
    Ack::Canned {
        id: "no-timer-running".to_string(),
        phrase: "No timer running.".to_string(),
    }
}

/// Fixed timer-ack: refusal spoken when `start_timer` hits the cap (4
/// concurrent timers) — multi-timer-core group 1 (2026-07-21 triage
/// decision: refuse, never evict). A brand-new phrase with no existing
/// canned WAV, so it goes through Piper per the house canned-vs-Piper
/// pattern (canned only when a manifest entry already exists).
pub fn ack_at_cap() -> Ack {
    Ack::Speak("You already have four timers — cancel one first.".to_string())
}

/// Fixed ack for the `stop everything` panic verb: "Stopped everything."
pub fn ack_stopped_everything() -> Ack {
    Ack::Canned {
        id: "stopped-everything".to_string(),
        phrase: "Stopped everything.".to_string(),
    }
}

/// Every canned id the timer and stop-everything skills can request via the
/// confirmation seam. The single source of truth for the manifest-drift test
/// ([`crate::canned_lookup::tts_canned_lookup_matches_manifest`]) — the
/// absence of such a guard on this path is why the dead ack survived two
/// months. Must stay in lockstep with the generators above.
pub fn all_timer_canned_ids() -> Vec<String> {
    let mut ids = Vec::new();
    // ack_for_set canned range: 1..=60, 90, 120 minutes.
    for minutes in 1..=60 {
        ids.push(format!("timer-set-{minutes}-minutes"));
    }
    ids.push("timer-set-90-minutes".to_string());
    ids.push("timer-set-120-minutes".to_string());
    // ack_for_extend canned range: 1..=30 minutes.
    for minutes in 1..=30 {
        ids.push(format!("added-{minutes}-minutes"));
    }
    // Fixed acks.
    ids.push("timer-cancelled".to_string());
    ids.push("timer-paused".to_string());
    ids.push("timer-resumed".to_string());
    ids.push("no-timer-running".to_string());
    ids.push("stopped-everything".to_string());
    ids
}

/// What to say after a fired timer's chime: `None` for a lone timer
/// (chime-only), else "Your 10-minute timer is done." — the label replaces
/// the duration when one exists. Always Piper (arbitrary durations/labels
/// can't be canned).
pub fn fire_announcement(timer: &super::Timer) -> Option<String> {
    if !timer.coexisted {
        return None;
    }
    let name = match timer.label.as_deref().map(str::trim) {
        Some(label) if !label.is_empty() => label.to_string(),
        _ => duration_adjective(timer.duration),
    };
    Some(format!("Your {name} timer is done."))
}

/// Compound-adjective form of a duration: "10-minute", "1-hour-30-minute",
/// "45-second".
fn duration_adjective(d: Duration) -> String {
    let secs = d.as_secs();
    let (hours, minutes, seconds) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let mut parts = Vec::new();
    if hours > 0 {
        parts.push(format!("{hours}-hour"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}-minute"));
    }
    if seconds > 0 || parts.is_empty() {
        parts.push(format!("{seconds}-second"));
    }
    parts.join("-")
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

    fn canned(ack: &Ack) -> Option<(&str, &str)> {
        match ack {
            Ack::Canned { id, phrase } => Some((id.as_str(), phrase.as_str())),
            Ack::Speak(_) => None,
        }
    }

    fn spoken(ack: &Ack) -> Option<&str> {
        match ack {
            Ack::Speak(phrase) => Some(phrase.as_str()),
            Ack::Canned { .. } => None,
        }
    }

    #[test]
    fn set_10_minutes_uses_canned() {
        let a = ack_for_set(Duration::from_secs(600));
        let (id, phrase) = canned(&a).expect("canned");
        assert_eq!(id, "timer-set-10-minutes");
        assert!(phrase.starts_with("Timer set for "), "got {phrase}");
    }

    #[test]
    fn set_unusual_duration_falls_back_to_piper() {
        let a = ack_for_set(Duration::from_secs(47 * 60 + 12));
        let p = spoken(&a).expect("piper");
        assert!(p.starts_with("Timer set for "), "got {p}");
    }

    #[test]
    fn set_90_and_120_minutes_canned() {
        assert_eq!(
            canned(&ack_for_set(Duration::from_secs(90 * 60)))
                .unwrap()
                .0,
            "timer-set-90-minutes"
        );
        assert_eq!(
            canned(&ack_for_set(Duration::from_secs(120 * 60)))
                .unwrap()
                .0,
            "timer-set-120-minutes"
        );
    }

    #[test]
    fn set_salvaged_is_always_piper_with_undo_hint() {
        // `salvaged-state-change-announce-undo`: even a duration that
        // would normally get a canned WAV (10 minutes) must go through
        // Piper with the announce+undo wording once the extraction is
        // low-trust — the wording must never collide with the trusted-
        // path canned ack.
        let a = ack_for_set_salvaged(Duration::from_secs(600));
        let p = spoken(&a).expect("salvaged ack is always Piper, never canned");
        assert!(p.contains("10 minutes"), "got {p}");
        assert!(p.to_lowercase().contains("cancel"), "got {p}");
        assert_ne!(p, "Timer set for 10 minutes");
    }

    #[test]
    fn extend_5_minutes_uses_canned() {
        let a = ack_for_extend(Duration::from_secs(300));
        assert_eq!(canned(&a).unwrap().0, "added-5-minutes");
    }

    #[test]
    fn extend_unusual_falls_back() {
        let a = ack_for_extend(Duration::from_secs(45));
        assert!(spoken(&a).unwrap().starts_with("Added "));
    }

    #[test]
    fn query_remaining_uses_piper() {
        let a = ack_for_query(Duration::from_secs(245), false);
        assert!(spoken(&a).unwrap().contains("remaining"));
    }

    #[test]
    fn query_paused_carries_paused_prefix() {
        let a = ack_for_query(Duration::from_secs(60), true);
        assert!(spoken(&a).unwrap().starts_with("Paused. "));
    }

    #[test]
    fn query_zero_says_times_up() {
        let a = ack_for_query(Duration::ZERO, false);
        assert_eq!(spoken(&a).unwrap(), "Time's up.");
    }

    #[test]
    fn fixed_acks_carry_bare_ids() {
        assert_eq!(canned(&ack_cancelled()).unwrap().0, "timer-cancelled");
        assert_eq!(canned(&ack_paused()).unwrap().0, "timer-paused");
        assert_eq!(canned(&ack_resumed()).unwrap().0, "timer-resumed");
        assert_eq!(canned(&ack_no_timer()).unwrap().0, "no-timer-running");
        assert_eq!(
            canned(&ack_stopped_everything()).unwrap().0,
            "stopped-everything"
        );
    }

    #[test]
    fn into_confirmation_maps_canned_and_spoken() {
        let c = ack_for_set(Duration::from_secs(600)).into_confirmation();
        assert_eq!(c.canned_id_hint.as_deref(), Some("timer-set-10-minutes"));
        assert!(c.text.starts_with("Timer set for "));

        let s = ack_for_query(Duration::from_secs(60), false).into_confirmation();
        assert!(s.canned_id_hint.is_none());
    }

    #[test]
    fn all_timer_canned_ids_covers_generators() {
        let ids: std::collections::HashSet<String> = all_timer_canned_ids().into_iter().collect();
        // Every canned id a generator can emit must be enumerated.
        assert!(ids.contains(canned(&ack_for_set(Duration::from_secs(600))).unwrap().0));
        assert!(ids.contains(canned(&ack_for_extend(Duration::from_secs(300))).unwrap().0));
        assert!(ids.contains(canned(&ack_stopped_everything()).unwrap().0));
        assert_eq!(ids.len(), all_timer_canned_ids().len(), "no duplicate ids");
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

    fn fired(secs: u64, label: Option<&str>, coexisted: bool) -> crate::timer::Timer {
        crate::timer::Timer {
            id: uuid::Uuid::new_v4(),
            label: label.map(str::to_string),
            duration: Duration::from_secs(secs),
            started_at: chrono::Utc::now(),
            paused_at: None,
            coexisted,
        }
    }

    #[test]
    fn fire_announcement_only_for_coexisting_timers() {
        assert_eq!(fire_announcement(&fired(600, None, false)), None);
        assert_eq!(
            fire_announcement(&fired(600, None, true)).as_deref(),
            Some("Your 10-minute timer is done.")
        );
        assert_eq!(
            fire_announcement(&fired(5400, None, true)).as_deref(),
            Some("Your 1-hour-30-minute timer is done.")
        );
        assert_eq!(
            fire_announcement(&fired(45, None, true)).as_deref(),
            Some("Your 45-second timer is done.")
        );
        assert_eq!(
            fire_announcement(&fired(600, Some("pasta"), true)).as_deref(),
            Some("Your pasta timer is done."),
            "label replaces the duration (issue 05 forward hook)"
        );
    }
}
