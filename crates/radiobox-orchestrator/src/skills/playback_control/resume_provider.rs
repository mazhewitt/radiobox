//! Voice adapter for provider-named resume ("resume the BBC", "resume
//! Spotify"). Calls the shared `playback_ops::resume_provider` core, then
//! renders the title/time-aware spoken confirmation (or the provider-specific
//! "nothing playing" message). See `provider-named-resume` design D2/D4/D6.

use radiobox_voice::skill::{IntentVia, SkillFailure, SkillOutcome};
use radiobox_voice::{ResolvedCommand, ResumeTarget};
use serde_json::json;

use crate::confirmation::dispatch_confirmation;
use crate::http::app_error_to_skill_failure;
use crate::playback_ops::{resume_provider, ResumeProviderOutcome};
use crate::skills::bbc::station_label;
use crate::skills::shared::activation_args_for;
use crate::skills::OrchestratorContext;

pub(super) async fn dispatch_resume_provider(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    target: ResumeTarget,
) -> Result<SkillOutcome, SkillFailure> {
    let outcome = match resume_provider(&ctx.state, target).await {
        Ok(o) => o,
        Err(err) => {
            // Map the structured ops error to the shared AppError/skill
            // failure so the spoken error machinery handles it.
            let app = crate::http::AppError::PlaybackFailed {
                tool: Some("playback_control".to_string()),
                message: err.to_string(),
            };
            return Err(app_error_to_skill_failure(app));
        }
    };

    let phrase = confirmation_phrase(&outcome);
    let tts = match &phrase {
        Some(text) => dispatch_confirmation(&ctx.state, text).await,
        None => None,
    };

    let mut result = json!({
        "heard_text": resolved.heard_text,
        "action": "resume_provider",
        "target": match target {
            ResumeTarget::Bbc => "bbc",
            ResumeTarget::Spotify => "spotify",
        },
        "outcome": outcome_label(&outcome),
    });
    if let Some(tts) = tts {
        if let Ok(value) = serde_json::to_value(&tts) {
            result["tts"] = value;
        }
    }

    Ok(SkillOutcome {
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: None,
        activation_args: activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
    })
}

fn outcome_label(outcome: &ResumeProviderOutcome) -> &'static str {
    match outcome {
        ResumeProviderOutcome::BbcLive { .. } => "bbc_live",
        ResumeProviderOutcome::BbcOnDemand { .. } => "bbc_on_demand",
        ResumeProviderOutcome::Spotify { .. } => "spotify",
        ResumeProviderOutcome::NothingPlaying { .. } => "nothing_playing",
    }
}

/// The spoken phrase for a resume outcome, or `None` when nothing should be
/// spoken (warm Spotify resume — music is the ack). See design D6.
fn confirmation_phrase(outcome: &ResumeProviderOutcome) -> Option<String> {
    match outcome {
        ResumeProviderOutcome::BbcLive {
            station_id,
            clock_time: Some((h, m)),
        } => Some(format!(
            "Resuming {} from {}",
            station_label(station_id),
            spoken_clock_time(*h, *m)
        )),
        ResumeProviderOutcome::BbcLive {
            station_id,
            clock_time: None,
        } => Some(format!("Resuming {}", station_label(station_id))),
        ResumeProviderOutcome::BbcOnDemand { title } => Some(format!("Resuming {title}")),
        // Music is the ack for Spotify; stay silent on success.
        ResumeProviderOutcome::Spotify { .. } => None,
        ResumeProviderOutcome::NothingPlaying {
            target: ResumeTarget::Bbc,
        } => Some("There's nothing playing on the BBC right now.".to_string()),
        ResumeProviderOutcome::NothingPlaying {
            target: ResumeTarget::Spotify,
        } => Some("There's nothing playing on Spotify right now.".to_string()),
    }
}

/// Render a 24-hour clock into spoken English, e.g. (16, 44) → "four
/// forty-four pm", (9, 5) → "nine oh five am", (13, 0) → "one o'clock pm".
fn spoken_clock_time(hour24: u32, minute: u32) -> String {
    let meridiem = if hour24 < 12 { "am" } else { "pm" };
    let hour12 = match hour24 % 12 {
        0 => 12,
        h => h,
    };
    let hour_w = number_words(hour12);
    match minute {
        0 => format!("{hour_w} o'clock {meridiem}"),
        1..=9 => format!("{hour_w} oh {} {meridiem}", number_words(minute)),
        _ => format!("{hour_w} {} {meridiem}", number_words(minute)),
    }
}

/// Spell 0–59 in English words (e.g. 44 → "forty-four"). Sufficient for
/// clock hours/minutes; out-of-range values fall back to the digits.
fn number_words(n: u32) -> String {
    const ONES: [&str; 20] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 6] = ["", "", "twenty", "thirty", "forty", "fifty"];
    match n {
        0..=19 => ONES[n as usize].to_string(),
        20..=59 => {
            let tens = TENS[(n / 10) as usize];
            let ones = n % 10;
            if ones == 0 {
                tens.to_string()
            } else {
                format!("{tens}-{}", ONES[ones as usize])
            }
        }
        _ => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── §5.3 confirmation variants ─────────────────────────────────────

    #[test]
    fn live_with_cursor_announces_broadcast_time() {
        let outcome = ResumeProviderOutcome::BbcLive {
            station_id: "bbc_radio_fourfm".to_string(),
            clock_time: Some((16, 44)),
        };
        assert_eq!(
            confirmation_phrase(&outcome).as_deref(),
            Some("Resuming BBC Radio 4 from four forty-four pm")
        );
    }

    #[test]
    fn on_demand_announces_title_only() {
        let outcome = ResumeProviderOutcome::BbcOnDemand {
            title: "The Food Programme".to_string(),
        };
        assert_eq!(
            confirmation_phrase(&outcome).as_deref(),
            Some("Resuming The Food Programme")
        );
    }

    #[test]
    fn live_no_cursor_announces_station_only() {
        let outcome = ResumeProviderOutcome::BbcLive {
            station_id: "bbc_radio_fourfm".to_string(),
            clock_time: None,
        };
        assert_eq!(
            confirmation_phrase(&outcome).as_deref(),
            Some("Resuming BBC Radio 4")
        );
    }

    #[test]
    fn spotify_resume_is_silent() {
        let outcome = ResumeProviderOutcome::Spotify {
            name: "Daily Mix 1".to_string(),
        };
        assert_eq!(confirmation_phrase(&outcome), None);
    }

    #[test]
    fn nothing_playing_speaks_provider_specific_error() {
        assert_eq!(
            confirmation_phrase(&ResumeProviderOutcome::NothingPlaying {
                target: ResumeTarget::Bbc
            })
            .as_deref(),
            Some("There's nothing playing on the BBC right now.")
        );
        assert_eq!(
            confirmation_phrase(&ResumeProviderOutcome::NothingPlaying {
                target: ResumeTarget::Spotify
            })
            .as_deref(),
            Some("There's nothing playing on Spotify right now.")
        );
    }

    // ── clock-time rendering ───────────────────────────────────────────

    #[test]
    fn clock_time_rendering() {
        assert_eq!(spoken_clock_time(16, 44), "four forty-four pm");
        assert_eq!(spoken_clock_time(9, 5), "nine oh five am");
        assert_eq!(spoken_clock_time(13, 0), "one o'clock pm");
        assert_eq!(spoken_clock_time(0, 30), "twelve thirty am");
        assert_eq!(spoken_clock_time(12, 0), "twelve o'clock pm");
        assert_eq!(spoken_clock_time(23, 59), "eleven fifty-nine pm");
    }
}
