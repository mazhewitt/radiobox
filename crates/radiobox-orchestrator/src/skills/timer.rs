//! TimerSkill — closed-vocab timer commands (start, cancel, pause, resume,
//! extend, query). Owns its dispatch directly: each arm calls
//! `TimerService` (with chime + resolver side effects where appropriate)
//! and produces a `SkillOutcome`. No `dispatch_via_legacy` indirection.
//!
//! `RADIOBOX_TIMERS_ENABLED=false` short-circuits every arm to a
//! `feature_disabled` outcome before any side effect runs.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_voice::skill::{
    Claim, Confirmation, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest,
    SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::{json, Value};

use radiobox_common::skill_prompts::{timer_tools, TIMER_PROMPT_FRAGMENT};

use super::duration::parse_duration;
use super::scoped_extract::{classify_voice_error, scoped_extract_with_salvage};
use super::shared::normalise_utterance;
use super::OrchestratorContext;

/// Scoped LLM-call system prompt for TimerSkill: universal preamble +
/// timer's own per-tool guidance and few-shots. Cross-skill rules
/// (bare-pause / bare-stop → `playback_control`, "timer keyword
/// required") are deliberately absent — the scoped tool list contains
/// only timer tools, so the cross-skill choice doesn't arise. Anchors
/// for `start_timer`, `cancel_timer`, `extend_timer`, `query_timer` stay
/// because they describe how to parse timer's own utterances.
pub(crate) const TIMER_SCOPED_SYSTEM_PROMPT: &str = "\
You are the timer intent parser for a household voice assistant. The user is asking about a kitchen-style countdown timer. Emit exactly one tool call from this set: `start_timer`, `cancel_timer`, `pause_timer`, `resume_timer`, `extend_timer`, `query_timer`.

- `start_timer` — for 'set a timer', 'set a timer for N', 'start a N-minute timer'. Convert the duration phrase to TOTAL SECONDS in `duration_secs`.
- `cancel_timer` / `pause_timer` / `resume_timer` — when the user says 'cancel the timer', 'stop the timer', 'pause the timer', 'resume the timer'. 'cancel timer' / 'stop timer' / 'stop the timer' all map to `cancel_timer`.
- `extend_timer` — for 'add N minutes', 'add N minutes to the timer', 'give it another N minutes'. Convert to total seconds in `delta_secs`.
- `query_timer` — for 'how long left', 'how much time left', 'how much time on the timer'.

Timer examples (always emit a tool call — NEVER refuse):
- 'set a 10 minute timer' → start_timer(duration_secs=600)
- 'set a timer for 10 minutes' → start_timer(duration_secs=600)
- 'set a one minute timer' → start_timer(duration_secs=60)
- 'set a timer for ten minutes' → start_timer(duration_secs=600)
- 'set a timer for twenty-five minutes' → start_timer(duration_secs=1500)
- 'set a half hour timer' → start_timer(duration_secs=1800)
- 'set a timer for an hour and a half' → start_timer(duration_secs=5400)
- 'set a 30 second timer' → start_timer(duration_secs=30)
- 'cancel the timer' → cancel_timer()
- 'stop the timer' → cancel_timer()
- 'stop timer' → cancel_timer()
- 'pause the timer' → pause_timer()
- 'resume the timer' → resume_timer()
- 'add 5 minutes' → extend_timer(delta_secs=300)
- 'add 5 minutes to the timer' → extend_timer(delta_secs=300)
- 'how long left' → query_timer()
- 'how much time left' → query_timer()

Other rules:
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

struct TimerPattern {
    regex: Regex,
    handler: fn(&regex::Captures<'_>) -> Option<ResolvedPlayable>,
}

static TIMER_PATTERNS: LazyLock<Vec<TimerPattern>> = LazyLock::new(|| {
    let mk =
        |re: &str, handler: fn(&regex::Captures<'_>) -> Option<ResolvedPlayable>| TimerPattern {
            regex: Regex::new(re).unwrap(),
            handler,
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
                Some(ResolvedPlayable::StartTimer {
                    duration_secs: secs,
                })
            },
        ),
        // Belt-and-braces: bare "<set|start> timer <duration>" without a
        // linking "for"/"of". UTM smoke test surfaced this gap — "set
        // timer 10 seconds" used to fall through to the LLM audio path.
        mk(r"^(?:set|start) (?:a |the )?timer (?P<dur>.+)$", |c| {
            let dur = c.name("dur")?.as_str();
            let secs = parse_duration(dur)?;
            Some(ResolvedPlayable::StartTimer {
                duration_secs: secs,
            })
        }),
    ]
});

pub struct TimerSkill;

impl TimerSkill {
    pub fn new() -> Self {
        Self
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        for entry in TIMER_PATTERNS.iter() {
            if let Some(caps) = entry.regex.captures(&normalised) {
                if let Some(playable) = (entry.handler)(&caps) {
                    return Some(ResolvedCommand {
                        playable,
                        heard_text: utt.text.trim().to_string(),
                    });
                }
            }
        }
        None
    }
}

impl Default for TimerSkill {
    fn default() -> Self {
        Self::new()
    }
}

static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: true,
    aggregator_order: Some(4),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for TimerSkill {
    fn id(&self) -> &'static str {
        "timer"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "kitchen-style countdown timers — set, cancel, pause, resume, extend, or query the running timer"
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        // Regex-claimed: never salvaged (there is no LLM extraction on
        // this path to be low-trust about).
        Some(dispatch_timer(ctx, &resolved, IntentVia::Regex, false).await)
    }

    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        let resolved = Self::match_regex(utt)?;
        Some(
            Claim::empty()
                .with_resolved(resolved)
                .with_diagnostic("timer"),
        )
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        mut claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        if let Some(resolved) = claim.stored_resolved.take() {
            return dispatch_timer(ctx, &resolved, IntentVia::Regex, false).await;
        }
        // `salvaged-state-change-announce-undo`: the low-trust provenance
        // signal (F4/F5 — a picker-classified "timer" utterance whose
        // scoped extraction fell back to prose-salvage) rides on the
        // `ToolCall` itself. `scoped_extract_with_salvage` records it on
        // the `voice.intent` span (nightly audit, issue 06) before the
        // span ends and hands it back here, so an armed `start_timer`
        // gets the announce+undo confirmation instead of the
        // trusted-path ack.
        let (resolved, salvaged) = scoped_extract_with_salvage(
            self.id(),
            TIMER_SCOPED_SYSTEM_PROMPT,
            &timer_tools(),
            &utt.text,
        )
        .await
        .map_err(|e| SkillFailure::new(classify_voice_error(&e), e.to_string()))?;
        match &resolved.playable {
            ResolvedPlayable::StartTimer { .. }
            | ResolvedPlayable::CancelTimer
            | ResolvedPlayable::PauseTimer
            | ResolvedPlayable::ResumeTimer
            | ResolvedPlayable::ExtendTimer { .. }
            | ResolvedPlayable::QueryTimer => {}
            other => {
                return Err(SkillFailure::new(
                    SkillFailureKind::Internal,
                    format!("timer scoped dispatch resolved a non-timer tool: {other:?}"),
                ));
            }
        }
        dispatch_timer(ctx, &resolved, IntentVia::Llm, salvaged).await
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(TIMER_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        timer_tools()
    }

    fn help_fragment(&self) -> Option<&'static radiobox_common::help_topics::HelpTopic> {
        Some(&radiobox_common::help_topics::TIMERS)
    }
}

/// Dispatch a pre-resolved timer command. Exposed so `BbcSkill` can call
/// it when the LLM returns a timer tool from open-vocab audio.
///
/// `salvaged` is `salvaged-state-change-announce-undo`'s low-trust
/// provenance flag: `true` when the winning tool call was recovered via
/// prose-salvage (or, later, another retry/fallback extraction path)
/// rather than the structured happy path. Regex-claimed dispatch always
/// passes `false` — there is no LLM extraction to be low-trust about.
/// Only `start_timer` changes behaviour on `salvaged`: the timer still
/// arms, but the spoken confirmation becomes announce+undo instead of the
/// normal canned/Piper ack (see `execute_start_timer`). `cancel_timer` is
/// also state-changing but is left unchanged on `salvaged`: cancelling
/// already announces "Timer cancelled" — the natural response already
/// discloses the state change, so no separate undo affordance is needed.
pub(crate) async fn dispatch_timer(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    salvaged: bool,
) -> Result<SkillOutcome, SkillFailure> {
    // voice-timers §8.2 — emergency disable.
    if !ctx.state.config.timers_enabled {
        let tool = timer_tool_name(&resolved.playable);
        return Ok(SkillOutcome {
            reply_text: None,
            via,
            tool: Some(tool.to_string()),
            result: json!({
                "command": tool,
                "state": "feature_disabled",
                "reason": "RADIOBOX_TIMERS_ENABLED=false on this host",
            }),
            confirmation: None,
            activation_args: super::shared::activation_args_for(resolved),
            attributed_skill: Some("timer"),
            follow_up: None,
        });
    }

    // Greppable audit line (mirrors `tool_call.salvaged_from_prose` in
    // `ollama.rs`) — counts how often a low-trust extraction reached a
    // state-changing timer action, for the nightly turn audit (issue 06).
    // `pause_timer` / `resume_timer` / `extend_timer` / `query_timer` are
    // excluded: only `start_timer` (arms new state) and `cancel_timer`
    // (tears down state) are in scope per the triage decision.
    if salvaged
        && matches!(
            resolved.playable,
            ResolvedPlayable::StartTimer { .. } | ResolvedPlayable::CancelTimer
        )
    {
        eprintln!(
            "radiobox.orchestrator state_change.salvaged=true tool={} heard_text={:?}",
            timer_tool_name(&resolved.playable),
            resolved.heard_text
        );
    }

    let (tool, result, confirmation) = match resolved.playable {
        ResolvedPlayable::StartTimer { duration_secs } => {
            let (r, c) = execute_start_timer(ctx, duration_secs, salvaged).await;
            ("start_timer", r, c)
        }
        ResolvedPlayable::CancelTimer => {
            let (r, c) = execute_cancel_timer(ctx).await;
            ("cancel_timer", r, c)
        }
        ResolvedPlayable::PauseTimer => {
            let (r, c) = execute_pause_timer(ctx);
            ("pause_timer", r, c)
        }
        ResolvedPlayable::ResumeTimer => {
            let (r, c) = execute_resume_timer(ctx);
            ("resume_timer", r, c)
        }
        ResolvedPlayable::ExtendTimer { delta_secs } => {
            let (r, c) = execute_extend_timer(ctx, delta_secs);
            ("extend_timer", r, c)
        }
        ResolvedPlayable::QueryTimer => {
            let (r, c) = execute_query_timer(ctx);
            ("query_timer", r, c)
        }
        ref other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_timer received non-timer playable: {other:?}"),
            ))
        }
    };

    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some(tool.to_string()),
        result,
        // The ack is spoken through the confirmation seam (canned-WAV via
        // /play-canned, Piper fallback) — the same path every other skill
        // uses. See `crate::timer::ack`.
        confirmation: Some(confirmation),
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("timer"),
        follow_up: None,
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

async fn execute_start_timer(
    ctx: &OrchestratorContext,
    duration_secs: u64,
    salvaged: bool,
) -> (Value, Confirmation) {
    // Starting a timer while the chime rings silences it (same rationale
    // as cancel: the user spoke to the box about timers, so they heard it).
    // `silence()` only stops the satellite chime; the fire task's own
    // restore step un-ducks the radio, keeping duck/restore balanced.
    let silenced_chime = ctx.state.chime.is_active();
    if silenced_chime {
        ctx.state.chime.silence().await;
    }
    let dur = std::time::Duration::from_secs(duration_secs);
    // Label-aware utterances are issue 05 — the voice surface never
    // supplies a label in this change.
    match ctx.state.timer_service.set(dur, None) {
        crate::timer::service::SetOutcome::Created(timer) => {
            // `salvaged-state-change-announce-undo`: the timer arms
            // identically either way — only the spoken confirmation
            // changes. A low-trust extraction must never arm silently.
            let confirmation = if salvaged {
                crate::timer::ack_for_set_salvaged(dur).into_confirmation()
            } else {
                crate::timer::ack_for_set(dur).into_confirmation()
            };
            let result = json!({
                "command": "start_timer",
                "timer_id": timer.id.to_string(),
                "duration_secs": duration_secs,
                "salvaged": salvaged,
                "silenced_chime": silenced_chime,
            });
            (result, confirmation)
        }
        crate::timer::service::SetOutcome::AtCap { candidates } => {
            // New refusal phrase — no canned WAV exists for it yet, so it
            // goes through Piper (house pattern: canned only when a
            // manifest entry already exists).
            let confirmation = crate::timer::ack_at_cap().into_confirmation();
            let result = json!({
                "command": "start_timer",
                "state": "at_cap",
                "timer_count": candidates.len(),
                "silenced_chime": silenced_chime,
            });
            (result, confirmation)
        }
    }
}

async fn execute_cancel_timer(ctx: &OrchestratorContext) -> (Value, Confirmation) {
    // Bare "cancel the timer" addresses the only timer, or (with several)
    // the most-recently-set one — today's voice behaviour, unchanged by
    // multi-timer-core (see voice-timers spec delta, "Addressing 'the
    // timer'"). Label-aware selection is issue 05.
    let prev = ctx
        .state
        .timer_service
        .cancel(crate::timer::service::Selector::MostRecent)
        .expect_most_recent();
    // A fired timer leaves the service, so a cancel that found a pending
    // timer B never addresses the ring in flight: cancelling B must not
    // silence timer A's ring (multi-timer fire pipeline). With nothing
    // pending, "cancel the timer" means the ringing one — silence it.
    let silenced_chime = match &prev {
        Some(t) => ctx.state.chime.is_ringing(t.id),
        None => ctx.state.chime.is_active(),
    };
    if silenced_chime {
        ctx.state.chime.silence().await;
    }
    let (ack, st) = match &prev {
        Some(_) => (crate::timer::ack_cancelled(), "cancelled"),
        None if silenced_chime => (crate::timer::ack_cancelled(), "chime_silenced"),
        None => (crate::timer::ack_no_timer(), "no_timer"),
    };
    let result = json!({
        "command": "cancel_timer",
        "state": st,
        "had_timer": prev.is_some(),
        "silenced_chime": silenced_chime,
    });
    (result, ack.into_confirmation())
}

fn execute_pause_timer(ctx: &OrchestratorContext) -> (Value, Confirmation) {
    let snap = ctx
        .state
        .timer_service
        .pause(crate::timer::service::Selector::MostRecent)
        .expect_most_recent();
    let (ack, st, had) = match &snap {
        Some(_) => (crate::timer::ack_paused(), "paused", true),
        None => (crate::timer::ack_no_timer(), "no_timer", false),
    };
    let result = json!({
        "command": "pause_timer",
        "state": st,
        "had_timer": had,
    });
    (result, ack.into_confirmation())
}

fn execute_resume_timer(ctx: &OrchestratorContext) -> (Value, Confirmation) {
    let snap = ctx
        .state
        .timer_service
        .resume(crate::timer::service::Selector::MostRecent)
        .expect_most_recent();
    let (ack, st, had) = match &snap {
        Some(_) => (crate::timer::ack_resumed(), "running", true),
        None => (crate::timer::ack_no_timer(), "no_timer", false),
    };
    let result = json!({
        "command": "resume_timer",
        "state": st,
        "had_timer": had,
    });
    (result, ack.into_confirmation())
}

fn execute_extend_timer(ctx: &OrchestratorContext, delta_secs: u64) -> (Value, Confirmation) {
    let delta = std::time::Duration::from_secs(delta_secs);
    let snap = ctx
        .state
        .timer_service
        .extend(delta, crate::timer::service::Selector::MostRecent)
        .expect_most_recent();
    match &snap {
        Some(t) => {
            let confirmation = crate::timer::ack_for_extend(delta).into_confirmation();
            let st = if t.is_paused() { "paused" } else { "running" };
            let result = json!({
                "command": "extend_timer",
                "delta_secs": delta_secs,
                "state": st,
                "had_timer": true,
            });
            (result, confirmation)
        }
        None => {
            let result = json!({
                "command": "extend_timer",
                "delta_secs": delta_secs,
                "state": "no_timer",
                "had_timer": false,
            });
            (result, crate::timer::ack_no_timer().into_confirmation())
        }
    }
}

fn execute_query_timer(ctx: &OrchestratorContext) -> (Value, Confirmation) {
    match ctx
        .state
        .timer_service
        .snapshot_with_remaining(crate::timer::service::Selector::MostRecent)
        .expect_most_recent()
    {
        Some((t, remaining)) => {
            // "How long left" is always Piper — the remaining time can't be
            // enumerated as a canned WAV.
            let confirmation =
                crate::timer::ack_for_query(remaining, t.is_paused()).into_confirmation();
            let result = json!({
                "command": "query_timer",
                "remaining_secs": remaining.as_secs(),
                "paused": t.is_paused(),
                "had_timer": true,
            });
            (result, confirmation)
        }
        None => {
            let result = json!({
                "command": "query_timer",
                "state": "no_timer",
                "had_timer": false,
            });
            (result, crate::timer::ack_no_timer().into_confirmation())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Characterisation for the shared-helper migration: an unreachable
    /// intent model on the scoped LLM path keeps its own failure kind
    /// (post_listen speaks a kind-specific phrase) rather than collapsing
    /// to `Internal`.
    #[tokio::test]
    async fn scoped_llm_path_maps_unreachable_ollama_to_its_own_kind() {
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        let cfg = crate::resolve::testutil::test_config("http://127.0.0.1:9".to_string());
        let ctx = OrchestratorContext::new(crate::server::ServerState::new(cfg).expect("state"));
        // Deliberately not regex-matchable, so `dispatch` takes the scoped
        // LLM path rather than the regex fast path.
        let utt = Utterance::text("could you get a countdown going for me");
        assert!(
            TimerSkill::match_regex(&utt).is_none(),
            "fixture must not be regex-claimable, or this tests nothing"
        );
        let failure = TimerSkill::new()
            .dispatch(&ctx, &utt, Claim::empty())
            .await
            .expect_err("unreachable ollama must fail the dispatch");
        // `OLLAMA_BASE_URL` is deliberately NOT removed: sibling tests in
        // this binary set the same value and run concurrently.

        assert_eq!(failure.kind, SkillFailureKind::OllamaUnreachable);
        assert!(
            failure.message.contains("127.0.0.1:1"),
            "message must name the unreachable endpoint: {:?}",
            failure.message
        );
    }

    #[test]
    fn matches_set_timer() {
        let r = TimerSkill::match_regex(&Utterance::text("set a five minute timer"))
            .expect("should match");
        assert!(matches!(
            r.playable,
            ResolvedPlayable::StartTimer { duration_secs: 300 }
        ));
    }

    #[test]
    fn matches_bare_set_timer_duration() {
        let r = TimerSkill::match_regex(&Utterance::text("set timer 10 seconds"))
            .expect("should match");
        assert!(matches!(
            r.playable,
            ResolvedPlayable::StartTimer { duration_secs: 10 }
        ));
    }

    #[test]
    fn matches_start_timer_30_secs() {
        let r =
            TimerSkill::match_regex(&Utterance::text("start timer 30 secs")).expect("should match");
        assert!(matches!(
            r.playable,
            ResolvedPlayable::StartTimer { duration_secs: 30 }
        ));
    }

    #[test]
    fn matches_cancel_timer() {
        let r =
            TimerSkill::match_regex(&Utterance::text("cancel the timer")).expect("should match");
        assert!(matches!(r.playable, ResolvedPlayable::CancelTimer));
    }

    #[test]
    fn matches_query_timer() {
        let r = TimerSkill::match_regex(&Utterance::text("how long left")).expect("should match");
        assert!(matches!(r.playable, ResolvedPlayable::QueryTimer));
    }

    #[test]
    fn matches_extend_timer() {
        let r = TimerSkill::match_regex(&Utterance::text("add 5 minutes")).expect("should match");
        assert!(matches!(
            r.playable,
            ResolvedPlayable::ExtendTimer { delta_secs: 300 }
        ));
    }

    #[test]
    fn rejects_non_timer() {
        assert!(TimerSkill::match_regex(&Utterance::text("play radio 4")).is_none());
        assert!(TimerSkill::match_regex(&Utterance::text("pause")).is_none());
        assert!(TimerSkill::match_regex(&Utterance::text("stop everything")).is_none());
    }

    #[test]
    fn skill_id_is_timer() {
        assert_eq!(TimerSkill::new().id(), "timer");
    }

    #[test]
    fn timer_scoped_tool_list_is_exactly_the_six_timer_tools() {
        let tools = timer_tools();
        let mut names: Vec<String> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        names.sort();
        let mut expected = vec![
            "cancel_timer".to_string(),
            "extend_timer".to_string(),
            "pause_timer".to_string(),
            "query_timer".to_string(),
            "resume_timer".to_string(),
            "start_timer".to_string(),
        ];
        expected.sort();
        assert_eq!(names, expected);
        let serialised = serde_json::to_string(&tools).expect("serialise");
        for forbidden in [
            "play_live_radio",
            "play_audio",
            "playback_control",
            "now_playing",
            "add_to_shopping_list",
            "weather_query",
            "stop_everything",
        ] {
            assert!(
                !serialised.contains(forbidden),
                "timer scoped tool list leaked tool name `{forbidden}`"
            );
        }
    }

    #[test]
    fn timer_scoped_prompt_excludes_cross_skill_rules() {
        let prompt = TIMER_SCOPED_SYSTEM_PROMPT;
        for forbidden in [
            "playback_control",
            "weather_query",
            "play_audio",
            "play_live_radio",
            "add_to_shopping_list",
            "stop_everything",
            "now_playing",
            "bare 'pause'",
            "bare 'stop'",
            "NOT a timer command",
        ] {
            assert!(
                !prompt.contains(forbidden),
                "timer scoped prompt leaked cross-skill rule `{forbidden}`"
            );
        }
    }

    #[test]
    fn timer_claim_preserves_regex_coverage() {
        for phrase in [
            "set a 10 minute timer",
            "cancel the timer",
            "pause the timer",
            "add 5 minutes",
            "how long left",
        ] {
            assert!(
                TimerSkill::match_regex(&Utterance::text(phrase)).is_some(),
                "timer regex (claim's probe) should match `{phrase}`"
            );
        }
    }

    #[test]
    fn claim_stashes_resolved_command() {
        // §1 of router-cleanup-and-classifier-picker: TimerSkill::claim
        // must stash the matched ResolvedCommand on the Claim so dispatch
        // can run the cached arm without re-running the regex.
        let resolved = TimerSkill::match_regex(&Utterance::text("set a 10 minute timer"))
            .expect("regex should match");
        let claim = Claim::empty()
            .with_resolved(resolved.clone())
            .with_diagnostic("timer");
        assert_eq!(claim.diagnostic.as_deref(), Some("timer"));
        let stashed = claim
            .stored_resolved
            .expect("with_resolved should populate stored_resolved");
        assert!(matches!(
            stashed.playable,
            ResolvedPlayable::StartTimer { duration_secs: 600 }
        ));
    }

    // ── salvaged-state-change-announce-undo ─────────────────────────
    //
    // F4 (2026-07-24): the picker classified a garbled seek request
    // ("forward wine, 25 minutes.") as `timer` at 0.9997 confidence;
    // TimerSkill's own scoped LLM call then fell back to prose-salvage
    // and armed a real 25-minute timer with no audible warning. These
    // tests exercise `dispatch_timer` — the skill-router-surface seam
    // both `TimerSkill::dispatch` (scoped) and the aggregator fallthrough
    // funnel through — with the `salvaged` flag set, per the triage
    // decision: announce + undo, not silence, not an extra confirm turn.

    use crate::config::Config;
    use crate::server::ServerState;

    fn timer_test_config() -> Config {
        Config {
            timer_state_path: std::env::temp_dir().join(format!(
                "radiobox-timer-salvage-test-{}.json",
                uuid::Uuid::new_v4()
            )),
            // Unlike most skill test configs, timers must actually be
            // ENABLED here — the whole point is asserting the timer arms.
            timers_enabled: true,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-timer-salvage-test-picker-weights.json",
            ),
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-timer-salvage-test-no-token.json",
            ),
            ..Config::test_default()
        }
    }

    fn timer_test_ctx() -> OrchestratorContext {
        OrchestratorContext::new(ServerState::new(timer_test_config()).expect("state"))
    }

    fn start_timer_resolved(duration_secs: u64, heard_text: &str) -> ResolvedCommand {
        ResolvedCommand {
            playable: ResolvedPlayable::StartTimer { duration_secs },
            heard_text: heard_text.to_string(),
        }
    }

    #[tokio::test]
    async fn structured_start_timer_confirmation_is_unchanged() {
        // Regression: happy-path extraction (salvaged = false) must keep
        // byte-identical confirmation text — no UX tax on clean input.
        let ctx = timer_test_ctx();
        let resolved = start_timer_resolved(600, "set a 10 minute timer");
        let outcome = dispatch_timer(&ctx, &resolved, IntentVia::Llm, false)
            .await
            .expect("dispatch ok");
        let confirmation = outcome.confirmation.expect("start_timer always confirms");
        assert_eq!(confirmation.text, "Timer set for 10 minutes");
        assert_eq!(
            confirmation.canned_id_hint.as_deref(),
            Some("timer-set-10-minutes"),
            "structured start_timer must keep using the canned-WAV path"
        );
    }

    #[tokio::test]
    async fn salvaged_start_timer_arms_and_announces_with_undo_hint() {
        // Acceptance: a salvaged start_timer must still arm the timer (no
        // silent no-op / downgrade to clarification — this IS the
        // state-changing action) but the confirmation must announce with
        // an undo affordance instead of the trusted-path ack.
        let ctx = timer_test_ctx();
        let resolved = start_timer_resolved(1500, "set a 25 minute timer");
        let outcome = dispatch_timer(&ctx, &resolved, IntentVia::Llm, true)
            .await
            .expect("dispatch ok");

        // The timer really armed.
        assert!(
            ctx.state
                .timer_service
                .snapshot_with_remaining(crate::timer::service::Selector::MostRecent)
                .expect_most_recent()
                .is_some(),
            "salvaged start_timer must still arm a real timer"
        );

        let confirmation = outcome.confirmation.expect("start_timer always confirms");
        assert!(
            confirmation.text.contains("cancel"),
            "salvaged start_timer confirmation must carry the undo hint, got {:?}",
            confirmation.text
        );
        assert_ne!(
            confirmation.text, "Timer set for 25 minutes",
            "salvaged path must not reuse the trusted-path ack verbatim"
        );
        assert!(
            confirmation.canned_id_hint.is_none(),
            "the announce+undo wording has no canned WAV — must go through Piper"
        );
    }

    #[tokio::test]
    async fn f4_replay_salvaged_start_timer_never_arms_silently() {
        // F4 replay shape (2026-07-24, turn_id 4daae538): ASR heard
        // "forward wine, 25 minutes." (a garbled seek request), the
        // picker classified it `timer` at 0.9997 confidence, and the
        // scoped extraction fell back to prose-salvage:
        // start_timer(duration_secs=1500, heard_text='forward wine, 25
        // minutes.'). That used to arm a 25-minute timer with NO spoken
        // warning. Assert it can no longer arm silently: the response
        // text must be non-empty and must carry the undo hint.
        let ctx = timer_test_ctx();
        let resolved = start_timer_resolved(1500, "forward wine, 25 minutes.");
        let outcome = dispatch_timer(&ctx, &resolved, IntentVia::Llm, true)
            .await
            .expect("dispatch ok");

        let confirmation = outcome
            .confirmation
            .expect("must never arm a timer with no confirmation at all");
        assert!(
            !confirmation.text.trim().is_empty(),
            "confirmation text must be non-empty — arming must never be silent"
        );
        assert!(
            confirmation.text.to_lowercase().contains("cancel"),
            "confirmation must contain the undo hint, got {:?}",
            confirmation.text
        );
    }

    // spec: voice-timers/variant-phrasings-are-accepted
    #[tokio::test]
    async fn variant_timer_phrasings_all_arm_600s_with_identical_confirmation() {
        let phrasings = [
            "set a timer for 10 minutes",
            "set a 10 minute timer",
            "set a timer for ten minutes",
        ];
        let mut confirmations = Vec::new();
        for phrase in phrasings {
            // Gemma side (offline proxy — the live model is not exercised):
            // the scoped prompt carries each phrasing as a few-shot mapped
            // to start_timer(duration_secs=600). In practice the regex
            // pre-claim below takes these phrasings before Gemma is asked.
            let few_shot = format!("'{phrase}' → start_timer(duration_secs=600)");
            assert!(
                TIMER_SCOPED_SYSTEM_PROMPT.contains(&few_shot),
                "scoped Gemma prompt must map {phrase:?} to start_timer 600"
            );
            let resolved = TimerSkill::match_regex(&Utterance::text(phrase))
                .unwrap_or_else(|| panic!("{phrase:?} must be claimed"));
            assert!(
                matches!(
                    resolved.playable,
                    ResolvedPlayable::StartTimer { duration_secs: 600 }
                ),
                "{phrase:?} must resolve to start_timer 600, got {:?}",
                resolved.playable
            );
            let ctx = timer_test_ctx();
            let outcome = dispatch_timer(&ctx, &resolved, IntentVia::Regex, false)
                .await
                .expect("dispatch ok");
            let armed = ctx
                .state
                .timer_service
                .snapshot_with_remaining(crate::timer::service::Selector::MostRecent)
                .expect_most_recent()
                .expect("timer must be armed");
            assert_eq!(
                armed.0.duration.as_secs(), 600,
                "{phrase:?} must record a 600 s timer"
            );
            let c = outcome.confirmation.expect("start_timer confirms");
            confirmations.push((c.text, c.canned_id_hint));
        }
        assert_eq!(confirmations[0].0, "Timer set for 10 minutes");
        assert!(
            confirmations.iter().all(|c| *c == confirmations[0]),
            "confirmation must be identical across phrasings: {confirmations:?}"
        );
    }

    // spec: voice-timers/a-salvaged-non-arming-timer-command-is-unaffected
    #[tokio::test]
    async fn salvaged_cancel_timer_cancels_with_unchanged_ack_and_audit_log() {
        if std::env::var("RADIOBOX_SALVAGED_CANCEL_CHILD").is_ok() {
            // Child process: run the dispatch so the parent can read stderr.
            let ctx = timer_test_ctx();
            let resolved = ResolvedCommand {
                playable: ResolvedPlayable::CancelTimer,
                heard_text: "cancel the timer".to_string(),
            };
            dispatch_timer(&ctx, &resolved, IntentVia::Llm, true)
                .await
                .expect("child dispatch ok");
            return;
        }
        let ctx = timer_test_ctx();
        let start = start_timer_resolved(300, "set a 5 minute timer");
        dispatch_timer(&ctx, &start, IntentVia::Regex, false)
            .await
            .expect("arm");
        let resolved = ResolvedCommand {
            playable: ResolvedPlayable::CancelTimer,
            heard_text: "cancel the timer".to_string(),
        };
        let outcome = dispatch_timer(&ctx, &resolved, IntentVia::Llm, true)
            .await
            .expect("dispatch ok");
        assert!(
            ctx.state
                .timer_service
                .snapshot_with_remaining(crate::timer::service::Selector::MostRecent)
                .expect_most_recent()
                .is_none(),
            "salvaged cancel_timer must cancel the timer"
        );
        let c = outcome.confirmation.expect("cancel confirms");
        assert_eq!(c.text, "Timer cancelled.");
        assert_eq!(c.canned_id_hint.as_deref(), Some("timer-cancelled"));
        assert_eq!(outcome.tool.as_deref(), Some("cancel_timer"));

        // Audit clause: the line goes to stderr, so observe it from a child
        // run of this same test — async and bounded, killed on timeout.
        let child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "skills::timer::tests::salvaged_cancel_timer_cancels_with_unchanged_ack_and_audit_log",
                "--nocapture",
            ])
            .env("RADIOBOX_SALVAGED_CANCEL_CHILD", "1")
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(std::time::Duration::from_secs(120), child)
            .await
            .expect("child test run timed out")
            .expect("spawn child");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "child run must execute exactly this test and pass: status={:?} stdout={stdout} stderr={stderr}",
            out.status
        );
        assert!(
            stderr.contains("state_change.salvaged=true tool=cancel_timer"),
            "audit line missing from child stderr: {stderr}"
        );
    }
}
