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
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: None,
        activation_args: activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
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
        // Live radio rejoins the live edge, so the confirmation is station-only.
        ResumeProviderOutcome::BbcLive { station_id } => {
            Some(format!("Resuming {}", station_label(station_id)))
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    // ── §5.3 confirmation variants ─────────────────────────────────────

    // spec: provider-named-resume/on-demand-programme-announces-title-only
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
    fn live_announces_station_only() {
        // Live resume rejoins the live edge, so it's always station-only.
        let outcome = ResumeProviderOutcome::BbcLive {
            station_id: "bbc_radio_fourfm".to_string(),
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

    // spec: provider-named-resume/bbc-never-played-this-session
    // spec: provider-named-resume/spotify-never-played-this-session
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
}
