//! TimerSkill — closed-vocab timer commands (start, cancel, pause, resume,
//! extend, query). Owns its dispatch directly: each arm calls
//! `TimerService` (with chime + resolver side effects where appropriate)
//! and produces a `SkillOutcome`. No `dispatch_via_legacy` indirection.
//!
//! `RADIOBOX_TIMERS_ENABLED=false` short-circuits every arm to a
//! `feature_disabled` outcome before any side effect runs.

use std::sync::LazyLock;

use radiobox_voice::skill::{
    IntentVia, Skill, SkillDispatchFuture, SkillFailure, SkillFailureKind, SkillMatch,
    SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::{json, Value};

use super::shared::normalise_utterance;
use super::OrchestratorContext;

struct TimerPattern {
    regex: Regex,
    handler: fn(&regex::Captures<'_>) -> Option<ResolvedPlayable>,
}

static TIMER_PATTERNS: LazyLock<Vec<TimerPattern>> = LazyLock::new(|| {
    let mk = |re: &str, handler: fn(&regex::Captures<'_>) -> Option<ResolvedPlayable>| {
        TimerPattern {
            regex: Regex::new(re).unwrap(),
            handler,
        }
    };
    // Order matters within a skill: more-specific patterns first so
    // "cancel the timer" matches before any bare playback fallback (the
    // bare playback patterns live in PlaybackControlSkill, registered
    // after TimerSkill, so the router already prevents shadowing).
    vec![
        mk(r"^(?:cancel|stop) (?:the )?timer$", |_| {
            Some(ResolvedPlayable::CancelTimer)
        }),
        mk(r"^pause (?:the )?timer$", |_| {
            Some(ResolvedPlayable::PauseTimer)
        }),
        mk(r"^resume (?:the )?timer$", |_| {
            Some(ResolvedPlayable::ResumeTimer)
        }),
        mk(
            r"^(?:how long (?:left|until|is left|is there|to go)(?: on (?:the )?timer)?|check (?:the )?timer|time (?:left|remaining))(?: on (?:the )?timer)?$",
            |_| Some(ResolvedPlayable::QueryTimer),
        ),
        mk(
            r"^(?:add (?P<dur>.+?)(?: to (?:the )?timer)?|extend (?:the )?timer (?:by )?(?P<dur2>.+))$",
            |c| {
                let dur = c.name("dur").or_else(|| c.name("dur2"))?.as_str();
                let secs = parse_duration(dur)?;
                Some(ResolvedPlayable::ExtendTimer { delta_secs: secs })
            },
        ),
        mk(
            r"^(?:set|start) (?:a |the )?(?:(?P<dur1>.+?) timer|timer (?:for |of )(?P<dur2>.+))$",
            |c| {
                let dur = c.name("dur1").or_else(|| c.name("dur2"))?.as_str();
                let secs = parse_duration(dur)?;
                Some(ResolvedPlayable::StartTimer { duration_secs: secs })
            },
        ),
        // Belt-and-braces: bare "<set|start> timer <duration>" without a
        // linking "for"/"of". UTM smoke test surfaced this gap — "set
        // timer 10 seconds" used to fall through to the LLM audio path.
        mk(
            r"^(?:set|start) (?:a |the )?timer (?P<dur>.+)$",
            |c| {
                let dur = c.name("dur")?.as_str();
                let secs = parse_duration(dur)?;
                Some(ResolvedPlayable::StartTimer { duration_secs: secs })
            },
        ),
    ]
});

/// Parse a duration phrase like "10 minutes", "an hour", "half an hour",
/// "an hour and a half" into seconds. Returns `None` for unrecognised
/// forms.
pub(crate) fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim();
    match s {
        "half an hour" | "half hour" | "a half hour" => return Some(1800),
        "half a minute" => return Some(30),
        "an hour and a half" | "a hour and a half" | "one and a half hours" => {
            return Some(5400)
        }
        _ => {}
    }
    if let Some(caps) = HALF_RE.captures(s) {
        let n_str = caps.name("n")?.as_str();
        let unit = caps.name("u")?.as_str();
        let n = word_to_int(n_str)?;
        let unit_secs = unit_to_secs(unit)?;
        return Some(n * unit_secs + unit_secs / 2);
    }
    let caps = NUMBER_UNIT_RE.captures(s)?;
    let n_str = caps.name("n")?.as_str();
    let unit = caps.name("u")?.as_str();
    let n = word_to_int(n_str)?;
    let unit_secs = unit_to_secs(unit)?;
    Some(n * unit_secs)
}

static HALF_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<n>[a-z]+|\d+) and a half (?P<u>seconds?|minutes?|hours?)$").unwrap()
});

static NUMBER_UNIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<n>\d+|an?|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|ninety)\s+(?P<u>seconds?|minutes?|hours?|secs?|mins?|hrs?)$"
    ).unwrap()
});

fn unit_to_secs(u: &str) -> Option<u64> {
    Some(match u {
        "second" | "seconds" | "sec" | "secs" => 1,
        "minute" | "minutes" | "min" | "mins" => 60,
        "hour" | "hours" | "hr" | "hrs" => 3600,
        _ => return None,
    })
}

fn word_to_int(s: &str) -> Option<u64> {
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    Some(match s {
        "a" | "an" | "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "ninety" => 90,
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub struct TimerMatch {
    pub resolved: ResolvedCommand,
}

pub struct TimerSkill;

impl TimerSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for TimerSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for TimerSkill {
    fn id(&self) -> &'static str {
        "timer"
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        for entry in TIMER_PATTERNS.iter() {
            if let Some(caps) = entry.regex.captures(&normalised) {
                if let Some(playable) = (entry.handler)(&caps) {
                    return Some(SkillMatch::new(TimerMatch {
                        resolved: ResolvedCommand {
                            playable,
                            heard_text: utt.text.trim().to_string(),
                        },
                    }));
                }
            }
        }
        None
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            let payload = m.downcast::<TimerMatch>().map_err(|_| {
                SkillFailure::new(
                    SkillFailureKind::Internal,
                    "TimerSkill received an unexpected SkillMatch payload",
                )
            })?;
            dispatch_timer(ctx, &payload.resolved, IntentVia::Regex).await
        })
    }
}

/// Dispatch a pre-resolved timer command. Exposed so `BbcSkill` can call
/// it when the LLM returns a timer tool from open-vocab audio.
pub(crate) async fn dispatch_timer(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    // voice-timers §8.2 — emergency disable.
    if !ctx.state.config.timers_enabled {
        let tool = timer_tool_name(&resolved.playable);
        return Ok(SkillOutcome {
            via,
            tool: Some(tool.to_string()),
            result: json!({
                "command": tool,
                "state": "feature_disabled",
                "reason": "RADIOBOX_TIMERS_ENABLED=false on this host",
            }),
            confirmation: None,
            activation_args: super::shared::activation_args_for(resolved),
            should_unpause_after: false,
        });
    }

    let (tool, result) = match resolved.playable {
        ResolvedPlayable::StartTimer { duration_secs } => {
            ("start_timer", execute_start_timer(ctx, duration_secs))
        }
        ResolvedPlayable::CancelTimer => ("cancel_timer", execute_cancel_timer(ctx).await),
        ResolvedPlayable::PauseTimer => ("pause_timer", execute_pause_timer(ctx)),
        ResolvedPlayable::ResumeTimer => ("resume_timer", execute_resume_timer(ctx)),
        ResolvedPlayable::ExtendTimer { delta_secs } => {
            ("extend_timer", execute_extend_timer(ctx, delta_secs))
        }
        ResolvedPlayable::QueryTimer => ("query_timer", execute_query_timer(ctx)),
        ref other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_timer received non-timer playable: {other:?}"),
            ))
        }
    };

    Ok(SkillOutcome {
        via,
        tool: Some(tool.to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        should_unpause_after: true,
    })
}

fn timer_tool_name(playable: &ResolvedPlayable) -> &'static str {
    match playable {
        ResolvedPlayable::StartTimer { .. } => "start_timer",
        ResolvedPlayable::CancelTimer => "cancel_timer",
        ResolvedPlayable::PauseTimer => "pause_timer",
        ResolvedPlayable::ResumeTimer => "resume_timer",
        ResolvedPlayable::ExtendTimer { .. } => "extend_timer",
        ResolvedPlayable::QueryTimer => "query_timer",
        _ => "timer",
    }
}

fn execute_start_timer(ctx: &OrchestratorContext, duration_secs: u64) -> Value {
    let dur = std::time::Duration::from_secs(duration_secs);
    let timer = ctx.state.timer_service.set(dur);
    let ack = crate::timer::ack_for_set(dur);
    json!({
        "command": "start_timer",
        "timer_id": timer.id.to_string(),
        "duration_secs": duration_secs,
        "canned_ack": ack.canned,
        "tts_fallback_phrase": ack.fallback_phrase,
    })
}

async fn execute_cancel_timer(ctx: &OrchestratorContext) -> Value {
    let prev = ctx.state.timer_service.cancel();
    // If the chime is firing, "cancel timer" / "stop timer" should silence
    // the alarm too — the user's intent is "I'm done with this timer".
    let silenced_chime = ctx.state.chime.is_active();
    if silenced_chime {
        ctx.state.chime.silence().await;
    }
    let (canned, st) = match &prev {
        Some(_) => ("timer-cancelled.wav", "cancelled"),
        None if silenced_chime => ("timer-cancelled.wav", "chime_silenced"),
        None => ("no-timer-running.wav", "no_timer"),
    };
    json!({
        "command": "cancel_timer",
        "state": st,
        "canned_ack": canned,
        "had_timer": prev.is_some(),
        "silenced_chime": silenced_chime,
    })
}

fn execute_pause_timer(ctx: &OrchestratorContext) -> Value {
    let snap = ctx.state.timer_service.pause();
    let (canned, st, had) = match &snap {
        Some(_) => ("timer-paused.wav", "paused", true),
        None => ("no-timer-running.wav", "no_timer", false),
    };
    json!({
        "command": "pause_timer",
        "state": st,
        "canned_ack": canned,
        "had_timer": had,
    })
}

fn execute_resume_timer(ctx: &OrchestratorContext) -> Value {
    let snap = ctx.state.timer_service.resume();
    let (canned, st, had) = match &snap {
        Some(_) => ("timer-resumed.wav", "running", true),
        None => ("no-timer-running.wav", "no_timer", false),
    };
    json!({
        "command": "resume_timer",
        "state": st,
        "canned_ack": canned,
        "had_timer": had,
    })
}

fn execute_extend_timer(ctx: &OrchestratorContext, delta_secs: u64) -> Value {
    let delta = std::time::Duration::from_secs(delta_secs);
    let snap = ctx.state.timer_service.extend(delta);
    match &snap {
        Some(t) => {
            let ack = crate::timer::ack_for_extend(delta);
            let st = if t.is_paused() { "paused" } else { "running" };
            json!({
                "command": "extend_timer",
                "delta_secs": delta_secs,
                "state": st,
                "canned_ack": ack.canned,
                "tts_fallback_phrase": ack.fallback_phrase,
                "had_timer": true,
            })
        }
        None => json!({
            "command": "extend_timer",
            "delta_secs": delta_secs,
            "state": "no_timer",
            "canned_ack": "no-timer-running.wav",
            "had_timer": false,
        }),
    }
}

fn execute_query_timer(ctx: &OrchestratorContext) -> Value {
    match ctx.state.timer_service.snapshot() {
        Some(t) => {
            let now = chrono::Utc::now();
            let remaining = t.remaining(now).unwrap_or(std::time::Duration::ZERO);
            let ack = crate::timer::ack_for_query(remaining, t.is_paused());
            json!({
                "command": "query_timer",
                "remaining_secs": remaining.as_secs(),
                "paused": t.is_paused(),
                "canned_ack": ack.canned,
                "tts_fallback_phrase": ack.fallback_phrase,
                "had_timer": true,
            })
        }
        None => json!({
            "command": "query_timer",
            "state": "no_timer",
            "canned_ack": "no-timer-running.wav",
            "had_timer": false,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_match_recognises_set_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("set a five minute timer"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().expect("payload");
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::StartTimer { duration_secs: 300 }
        ));
    }

    #[test]
    fn try_match_recognises_bare_set_timer_duration() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("set timer 10 seconds"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().expect("payload");
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::StartTimer { duration_secs: 10 }
        ));
    }

    #[test]
    fn try_match_recognises_start_timer_30_secs() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("start timer 30 secs"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().expect("payload");
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::StartTimer { duration_secs: 30 }
        ));
    }

    #[test]
    fn try_match_recognises_cancel_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("cancel the timer"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().unwrap();
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::CancelTimer
        ));
    }

    #[test]
    fn try_match_recognises_query_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("how long left"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().unwrap();
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::QueryTimer
        ));
    }

    #[test]
    fn try_match_recognises_extend_timer() {
        let skill = TimerSkill::new();
        let m = skill
            .try_match(&Utterance::text("add 5 minutes"))
            .expect("should match");
        let payload = m.downcast_ref::<TimerMatch>().unwrap();
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::ExtendTimer { delta_secs: 300 }
        ));
    }

    #[test]
    fn try_match_rejects_non_timer() {
        let skill = TimerSkill::new();
        assert!(skill.try_match(&Utterance::text("play radio 4")).is_none());
        assert!(skill.try_match(&Utterance::text("pause")).is_none());
        assert!(skill
            .try_match(&Utterance::text("stop everything"))
            .is_none());
    }

    #[test]
    fn skill_id_is_timer() {
        assert_eq!(TimerSkill::new().id(), "timer");
    }
}
