//! PlaybackControlSkill — bare playback verbs (pause, stop, resume, next,
//! louder/quieter). Owns its dispatch directly: applies the chime override
//! when active, then routes by verb into one of the sibling modules:
//!
//! - `pause_resume_stop` — Spotify branch for Pause/Stop/Resume (BBC branch
//!   goes via `http::execute_playback_control`, shared with the post_tool path)
//! - `skip`, `restart`, `volume`, `back_to_live` — thin voice adapters that
//!   call `crate::playback_ops::*` for provider-aware routing and wrap the
//!   structured outcome into a `SkillOutcome` (plus per-verb concerns: spoken
//!   confirmations, parallel Piper TTS for `back_to_live`, `note_provider_playing`
//!   side effects). The MCP path (`http/playback.rs`) calls the same
//!   `playback_ops::*` functions — that's the single owner of provider routing.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_common::skill_prompts::{playback_control_tools, PLAYBACK_CONTROL_PROMPT_FRAGMENT};
use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable, ResumeTarget};
use regex::Regex;
use serde_json::{json, Value};

use super::duration::parse_duration;
use super::shared::{chime_override_for_stop, normalise_utterance};
use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::{app_error_to_skill_failure, execute_playback_control};
use crate::spotify::Provider;

mod back_to_live;
#[cfg(test)]
mod bare_next_refused_on_bbc_episode_tests;
#[cfg(test)]
mod bare_resume_tests;
#[cfg(test)]
mod bare_stop_tests;
#[cfg(test)]
mod skill_routing_wakeword_stop_normalisation_tests;
mod pause_resume_stop;
#[cfg(test)]
mod playback_utterance_tests;
mod restart;
#[cfg(test)]
mod restart_live_out_of_buffer_tests;
#[cfg(test)]
mod restart_scenario_tests;
mod resume_provider;
#[cfg(test)]
mod rewind_paused_episode_tests;
mod seek;
#[cfg(test)]
mod seek_relative_dispatch_tests;
mod seek_resume;
#[cfg(test)]
mod seek_resume_tests;
#[cfg(test)]
mod skill_routing_regex_claims_tests;
mod skip;
#[cfg(test)]
mod skill_routing_jword_normalise_tests;
#[cfg(test)]
mod tests_common;
mod volume;
#[cfg(test)]
mod volume_set_voice_tests;
#[cfg(test)]
mod volume_set_out_of_range_voice_refusal_tests;

/// A playback regex entry. Static entries provide a fixed `PlaybackAction`;
/// dynamic entries (like `SeekRelative`) compute the action from regex
/// captures via `handler`, allowing the duration capture to feed into
/// `parse_duration`. A `handler` returning `None` means "regex matched but
/// the dynamic field (e.g. duration) couldn't be parsed — fall through to
/// the next pattern / aggregator."
struct PlaybackPattern {
    regex: Regex,
    action: Option<PlaybackAction>,
    handler: Option<fn(&regex::Captures<'_>) -> Option<PlaybackAction>>,
}

static PLAYBACK_PATTERNS: LazyLock<Vec<PlaybackPattern>> = LazyLock::new(|| {
    let mk = |re: &str, action: PlaybackAction| PlaybackPattern {
        regex: Regex::new(re).unwrap(),
        action: Some(action),
        handler: None,
    };
    let mk_dyn =
        |re: &str, handler: fn(&regex::Captures<'_>) -> Option<PlaybackAction>| PlaybackPattern {
            regex: Regex::new(re).unwrap(),
            action: None,
            handler: Some(handler),
        };
    vec![
        // `bye` is a common ASR mishearing of "stop" after the wake
        // phrase strips ("hey jarvis, stop" → ASR sometimes hears
        // "bye!" → normalise → "bye"). Map it to stop so the user's
        // intent lands even when ASR is shaky on that token.
        mk(r"^(?:stop|bye)$", PlaybackAction::Stop),
        mk(r"^pause$", PlaybackAction::Pause),
        mk(r"^resume$", PlaybackAction::Resume),
        // Provider-named resume — claimed here (ordered before bbc/spotify
        // via the manifest) so "resume spotify" never reaches play_spotify.
        // All anchored, so they cannot steal "play …" content utterances
        // (the short-resume shortcut at the end of this table is the one
        // unanchored exception, fenced to <= 5 words with no leading `play`).
        mk(
            r"^resume (?:the )?bbc$",
            PlaybackAction::ResumeProvider(ResumeTarget::Bbc),
        ),
        mk(
            r"^resume (?:the )?radio$",
            PlaybackAction::ResumeProvider(ResumeTarget::Bbc),
        ),
        mk(
            r"^resume spotify$",
            PlaybackAction::ResumeProvider(ResumeTarget::Spotify),
        ),
        mk(r"^(?:next|skip)$", PlaybackAction::Next),
        // Volume up/down — widened to the natural-language phrasings users
        // actually say so a degraded turn hits this 9 ms regex path instead
        // of falling into the (sometimes cold, ~14 s, occasionally erroring)
        // LLM aggregator. EVERY alternative stays anchored to the whole
        // normalised utterance (`^…$`) so this early playback slot still
        // cannot steal partial-match content utterances from BBC/Spotify —
        // see the MANIFEST comment below.
        mk(
            r"^(?:louder|turn (?:it|that)? ?up(?: a (?:bit|little))?|turn up (?:the volume|it|that)|volume up|up a (?:bit|little)|a (?:bit|little) louder|raise(?: the volume)?)$",
            PlaybackAction::VolumeUp,
        ),
        mk(
            r"^(?:quiet|quieten|quieter|turn (?:it|that)? ?down(?: a (?:bit|little))?|turn down (?:the volume|it|that)|volume down|down a (?:bit|little)|a (?:bit|little) quieter|lower(?: the volume)?)$",
            PlaybackAction::VolumeDown,
        ),
        mk_dyn(
            r"^(?:set (?:the )?)?volume(?: to)? (?P<lvl>10|[0-9]|zero|one|two|three|four|five|six|seven|eight|nine|ten)$",
            |c| {
                let lvl = c.name("lvl")?.as_str();
                let level: u8 = if let Ok(n) = lvl.parse() {
                    n
                } else {
                    match lvl {
                        "zero" => 0,
                        "one" => 1,
                        "two" => 2,
                        "three" => 3,
                        "four" => 4,
                        "five" => 5,
                        "six" => 6,
                        "seven" => 7,
                        "eight" => 8,
                        "nine" => 9,
                        "ten" => 10,
                        _ => return None,
                    }
                };
                Some(PlaybackAction::VolumeSet(level))
            },
        ),
        mk(
            r"^(?:previous|previous track|go back)$",
            PlaybackAction::Previous,
        ),
        mk(
            r"^(?:restart(?: (?:the )?(?:track|episode|programme))?|rewind to the (?:beginning|start)|start over|play (?:it )?again)$",
            PlaybackAction::Restart,
        ),
        // BackToLive: per the live-radio-rewind-via-manifest-shim change. Bare
        // `live` is intentionally excluded (collides with "play live <station>"
        // and conversational uses); requires at least two words.
        mk(
            r"^(?:back to live|go live|return to live|catch up(?: to live)?)$",
            PlaybackAction::BackToLive,
        ),
        // SeekRelative — time-based rewind. "go back" alone is claimed
        // above by Previous, so it requires a duration here.
        mk_dyn(r"^(?:rewind|go back|skip back) (?P<dur>.+)$", |c| {
            let dur = c.name("dur")?.as_str();
            let secs = parse_duration(dur)?;
            let delta = i32::try_from(secs).ok()?.checked_neg()?;
            Some(PlaybackAction::SeekRelative { delta_s: delta })
        }),
        // SeekRelative — time-based forward.
        mk_dyn(
            r"^(?:forward|fast forward|skip ahead|skip forward) (?P<dur>.+)$",
            |c| {
                let dur = c.name("dur")?.as_str();
                let secs = parse_duration(dur)?;
                let delta = i32::try_from(secs).ok()?;
                Some(PlaybackAction::SeekRelative { delta_s: delta })
            },
        ),
        // Short misheard-resume shortcut (.scratch/bbc-resume-after-pause/05):
        // "the job is resumed." / "HR was resumed." → bare Resume. The ONE
        // deliberately unanchored rule, kept LAST so every anchored pattern
        // (incl. provider-named resume) wins first, and fenced by
        // `short_resume`: <= 5 words, no leading `play`, no negation, no
        // provider name, and no object noun owned by a LATER skill's anchored
        // resume rule (`timer` — TimerSkill's `^resume (?:the )?timer$`;
        // playback-control dispatches before timer, so this fence is what
        // keeps "resume the timer" out of this slot).
        mk_dyn(r"^(?P<s>.*\b(?:resume|resumed|resuming)\b.*)$", |c| {
            short_resume(c.name("s")?.as_str())
        }),
    ]
});

const SHORT_RESUME_MAX_WORDS: usize = 5;

fn short_resume(normalised: &str) -> Option<PlaybackAction> {
    let words: Vec<&str> = normalised.split_whitespace().collect();
    if words.len() > SHORT_RESUME_MAX_WORDS || words.first() == Some(&"play") {
        return None;
    }
    let fenced = |w: &&str| {
        matches!(
            *w,
            "don't"
                | "dont"
                | "do"
                | "not"
                | "never"
                | "no"
                | "cancel"
                | "bbc"
                | "spotify"
                | "radio"
                | "timer"
                | "timers"
        )
    };
    if words.iter().any(fenced) {
        return None;
    }
    Some(PlaybackAction::Resume)
}

pub struct PlaybackControlSkill;

impl PlaybackControlSkill {
    pub fn new() -> Self {
        Self
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        for entry in PLAYBACK_PATTERNS.iter() {
            let Some(caps) = entry.regex.captures(&normalised) else {
                continue;
            };
            let action = match (entry.action, entry.handler) {
                (Some(a), _) => a,
                (None, Some(handler)) => match handler(&caps) {
                    Some(a) => a,
                    // Handler couldn't compute the action (e.g. duration
                    // didn't parse). Fall through to the next pattern.
                    None => continue,
                },
                (None, None) => continue,
            };
            return Some(ResolvedCommand {
                playable: ResolvedPlayable::Playback(action),
                heard_text: utt.text.trim().to_string(),
            });
        }
        None
    }
}

impl Default for PlaybackControlSkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Registered before BbcSkill and SpotifySkill so anchored playback
/// phrases ("restart the track", "previous track", "play it again") are
/// claimed here before SpotifySkill's exhaustive `\b(track|artist|…)\b`
/// regex or BBC's keyword claim can steal them. All PLAYBACK_PATTERNS are
/// fully anchored except the last-resort short-resume shortcut (<= 5 words,
/// no leading `play`, no provider name, no `timer`), so this earlier slot cannot
/// accidentally claim content-provider utterances.
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: Some(1),
    before: &["bbc", "spotify"],
};

#[async_trait]
impl Skill<OrchestratorContext> for PlaybackControlSkill {
    fn id(&self) -> &'static str {
        "playback-control"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        Some(dispatch_playback(ctx, &resolved, IntentVia::Regex).await)
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(PLAYBACK_CONTROL_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        playback_control_tools()
    }
}

/// Dispatch a pre-resolved playback command. Exposed so `BbcSkill` can
/// call it when the LLM returns `playback_control` from open-vocab audio.
pub(crate) async fn dispatch_playback(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(outcome) = chime_override_for_stop(ctx, resolved).await {
        return Ok(outcome);
    }

    let action = match &resolved.playable {
        ResolvedPlayable::Playback(a) => *a,
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_playback received non-playback playable: {other:?}"),
            ))
        }
    };
    let action_name = playback_action_name(action);

    // Provider-aware branch (per add-spotify-playback design D6).
    // When Spotify took ownership of playback (`current_provider ==
    // Spotify` set by a successful play_spotify dispatch), pause/stop/
    // resume must hit the Spotify Web API instead of mpv. The provider
    // flag is set only by content-provider success paths — pause does
    // NOT change it, so a subsequent pause still routes correctly.
    let provider = ctx.state.playback.current_provider().await;
    tracing::info!(
        target: "spotify",
        action = action_name,
        provider = ?provider,
        "playback_control provider branch",
    );

    // Next and Previous are provider-specific: Spotify supports them
    // (Web API skip), BBC live radio does not (graceful refusal with
    // spoken "there's nothing to skip on the radio"). Handle them here
    // before falling through to the request_action mapping used by
    // Pause/Resume/Stop.
    if matches!(action, PlaybackAction::Next | PlaybackAction::Previous) {
        return skip::dispatch_skip(ctx, resolved, via, action, action_name).await;
    }
    if let PlaybackAction::ResumeProvider(target) = action {
        return resume_provider::dispatch_resume_provider(ctx, resolved, via, target).await;
    }
    if matches!(action, PlaybackAction::Restart) {
        return restart::dispatch_restart(ctx, resolved, via).await;
    }
    if matches!(action, PlaybackAction::BackToLive) {
        return back_to_live::dispatch_back_to_live(ctx, resolved, via).await;
    }
    if matches!(
        action,
        PlaybackAction::VolumeUp | PlaybackAction::VolumeDown
    ) {
        return volume::dispatch_volume(ctx, resolved, via, action).await;
    }
    if let PlaybackAction::SeekRelative { delta_s } = action {
        return seek::dispatch_seek_relative(ctx, resolved, via, delta_s).await;
    }
    if let PlaybackAction::VolumeSet(level) = action {
        return volume::dispatch_volume_set(ctx, resolved, via, level).await;
    }

    let (request_action, confirmation_text) = match action {
        PlaybackAction::Pause => (PlaybackControlRequestAction::Pause, "Paused"),
        PlaybackAction::Resume => (PlaybackControlRequestAction::Resume, "Resumed playback"),
        PlaybackAction::Stop => (PlaybackControlRequestAction::Stop, "Stopped"),
        // All other variants are handled above — this arm is exhaustive for the
        // compiler but should never be reached at runtime.
        PlaybackAction::ResumeProvider(_)
        | PlaybackAction::Next
        | PlaybackAction::Previous
        | PlaybackAction::Restart
        | PlaybackAction::BackToLive
        | PlaybackAction::VolumeUp
        | PlaybackAction::VolumeDown
        | PlaybackAction::SeekRelative { .. }
        | PlaybackAction::VolumeSet(_) => unreachable!(),
    };

    if provider == Provider::Spotify {
        return pause_resume_stop::dispatch_spotify_playback(
            ctx,
            resolved,
            via,
            request_action,
            action_name,
        )
        .await;
    }

    // Concurrent confirmation + playback (preserves the legacy
    // execute_voice_post_action latency win).
    let (playback_result, tts) = tokio::join!(
        execute_playback_control(&ctx.state, request_action),
        dispatch_confirmation(&ctx.state, confirmation_text),
    );
    let playback = match playback_result {
        Ok(p) => p,
        Err(err) => {
            let mut failure = app_error_to_skill_failure(err);
            // Stop is a "user wants to be done" command — speaking an error
            // ("Sorry, I could not control playback") would be jarring.
            // Pause/resume failures still announce themselves.
            if matches!(request_action, PlaybackControlRequestAction::Stop) {
                failure.speak_error_on_failure = false;
            }
            if let Some(diag) = tts {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure.confirmation_tts = Some(value);
                }
            }
            return Err(failure);
        }
    };

    let mut result = json!({
        "heard_text": resolved.heard_text,
        "action": action_name,
        "playback": playback,
    });
    if let Some(tts) = tts {
        let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
        result["tts"] = diag;
    }

    // Playback intent transitions: Stop/Pause → UserStopped (no auto
    // resume on the next listen), Resume → Playing (clears UserStopped).
    // Skip / volume don't change the playing/stopped state.
    match request_action {
        PlaybackControlRequestAction::Pause | PlaybackControlRequestAction::Stop => {
            ctx.state.conversation.note_user_stopped().await;
        }
        PlaybackControlRequestAction::Resume => {
            ctx.state
                .conversation
                .note_provider_playing(Provider::Bbc)
                .await;
        }
        _ => {}
    }

    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
    })
}

pub(super) fn playback_action_name(action: PlaybackAction) -> &'static str {
    match action {
        PlaybackAction::Pause => "pause",
        PlaybackAction::Resume => "resume",
        PlaybackAction::ResumeProvider(_) => "resume_provider",
        PlaybackAction::Stop => "stop",
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
        PlaybackAction::Restart => "restart",
        PlaybackAction::BackToLive => "back_to_live",
        PlaybackAction::VolumeUp => "volume_up",
        PlaybackAction::VolumeDown => "volume_down",
        PlaybackAction::SeekRelative { .. } => "seek_relative",
        PlaybackAction::VolumeSet(_) => "volume_set",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn match_action(text: &str) -> PlaybackAction {
        let resolved = PlaybackControlSkill::match_regex(&Utterance::text(text)).expect("match");
        match resolved.playable {
            ResolvedPlayable::Playback(a) => a,
            other => panic!("expected Playback, got {:?}", other),
        }
    }

    #[test]
    fn pause_resume_stop() {
        assert_eq!(match_action("pause"), PlaybackAction::Pause);
        assert_eq!(match_action("resume"), PlaybackAction::Resume);
        assert_eq!(match_action("stop"), PlaybackAction::Stop);
        // `bye` is a common ASR mishearing of "stop" after the wake
        // phrase strips. Punctuation is stripped by normalise_utterance.
        assert_eq!(match_action("bye"), PlaybackAction::Stop);
        assert_eq!(match_action("bye!"), PlaybackAction::Stop);
    }

    // ── provider-named-resume: §3.3 recognition ────────────────────────

    // spec: provider-named-resume/bbc-resume-phrasings-claim
    #[test]
    fn resume_provider_bbc_phrasings() {
        for p in [
            "resume the bbc",
            "resume bbc",
            "resume the radio",
            "resume radio",
        ] {
            assert_eq!(
                match_action(p),
                PlaybackAction::ResumeProvider(ResumeTarget::Bbc),
                "{p:?} should resume BBC"
            );
        }
    }

    // spec: provider-named-resume/resume-spotify-is-claimed-by-playback-control-not-spotifyskill
    #[test]
    fn resume_provider_spotify_claims_here_not_play_spotify() {
        // Claimed by playback-control's regex → never falls through to
        // SpotifySkill's `\bspotify\b` → play_spotify.
        assert_eq!(
            match_action("resume spotify"),
            PlaybackAction::ResumeProvider(ResumeTarget::Spotify)
        );
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("resume spotify")).is_some(),
            "playback-control must claim 'resume spotify'"
        );
    }

    // spec: provider-named-resume/bare-resume-is-not-a-provider-named-resume
    #[test]
    fn bare_resume_is_not_provider_named() {
        assert_eq!(match_action("resume"), PlaybackAction::Resume);
    }

    // spec: provider-named-resume/jarvis-prefixed-provider-resume-claims
    #[test]
    fn jarvis_prefixed_provider_resume() {
        assert_eq!(
            match_action("jarvis resume the bbc"),
            PlaybackAction::ResumeProvider(ResumeTarget::Bbc)
        );
        assert_eq!(
            match_action("Jarvis, resume spotify."),
            PlaybackAction::ResumeProvider(ResumeTarget::Spotify)
        );
    }

    /// Anchoring guard: provider-named resume must not steal "play …" or
    /// trailing-content utterances.
    #[test]
    fn resume_provider_rejects_overreach() {
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("resume the bbc news")).is_none()
        );
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play spotify")).is_none());
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("resume spotify playlist"))
                .is_none()
        );
    }

    // .scratch/bbc-resume-after-pause/05: misheard short "resume" sightings.
    #[test]
    fn short_resume_sightings_claim_bare_resume() {
        assert_eq!(match_action("the job is resumed."), PlaybackAction::Resume);
        assert_eq!(match_action("HR was resumed."), PlaybackAction::Resume);
        assert_eq!(match_action("resuming"), PlaybackAction::Resume);
    }

    #[test]
    fn short_resume_shortcut_fences() {
        let none = |t: &str| PlaybackControlSkill::match_regex(&Utterance::text(t)).is_none();
        assert!(none("it was you."));
        assert!(none("talks resumed today in geneva after the break"));
        assert!(none("don't resume"));
        assert!(none("do not resume"));
        assert!(none("play resume radio"));
        assert!(none("play the resume podcast"));
        assert!(none("resume the bbc news"));
        assert!(none("resumes"));
        // "resume the timer" belongs to TimerSkill (dispatched after us).
        assert!(none("resume the timer"));
        assert!(none("resume timer"));
        assert_eq!(
            match_action("resume spotify"),
            PlaybackAction::ResumeProvider(ResumeTarget::Spotify)
        );
        assert_eq!(
            match_action("resume the bbc"),
            PlaybackAction::ResumeProvider(ResumeTarget::Bbc)
        );
    }

    #[test]
    fn next_louder_quieter() {
        assert_eq!(match_action("next"), PlaybackAction::Next);
        assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("quieter"), PlaybackAction::VolumeDown);
    }

    // ── voice-reliability-cold-start §3: natural-language volume forms ──

    // spec: skill-routing/a-bit-louder-claims-volumeup
    #[test]
    fn extended_volume_up_phrasings_claim() {
        for p in [
            "louder",
            "turn it up",
            "turn that up",
            "turn up",
            "volume up",
            "turn it up a bit",
            "turn up a little",
            "up a bit",
            "up a little",
            "a bit louder",
            "a little louder",
            "turn up the volume",
            "raise",
            "raise the volume",
        ] {
            assert_eq!(
                match_action(p),
                PlaybackAction::VolumeUp,
                "{p:?} should claim VolumeUp"
            );
        }
    }

    // spec: skill-routing/turn-it-down-a-bit-claims-volumedown
    // spec: skill-routing/quieten-claims-volumedown
    #[test]
    fn extended_volume_down_phrasings_claim() {
        for p in [
            "quieter",
            "quiet",
            "quieten",
            "turn it down",
            "turn that down",
            "turn down",
            "volume down",
            "turn it down a bit",
            "turn down a little",
            "down a bit",
            "down a little",
            "a bit quieter",
            "a little quieter",
            "turn down the volume",
            "lower",
            "lower the volume",
        ] {
            assert_eq!(
                match_action(p),
                PlaybackAction::VolumeDown,
                "{p:?} should claim VolumeDown"
            );
        }
    }

    /// Anchoring guard: the widened volume patterns must not steal
    /// content/timer/stop utterances from other skills.
    // spec: skill-routing/extended-volume-patterns-do-not-steal-non-volume-utterances
    #[test]
    fn extended_volume_patterns_do_not_steal_non_volume() {
        for p in [
            "play radio 4",
            "set a five minute timer",
            "stop everything",
            "turn up the radio", // content verb, not a volume command
            "lower the lights",  // belongs to control-lights
            "raise the alarm",   // not a volume command
            "play something quieter",
        ] {
            assert!(
                PlaybackControlSkill::match_regex(&Utterance::text(p)).is_none(),
                "{p:?} must NOT claim under the volume patterns"
            );
        }
    }

    /// §3.4 fall-through: an unrecoverable ASR mis-transcription
    /// ("quieter" → "quanta") is edit-distance ~4–5 from any volume verb
    /// and is not snapped by any heuristic — it falls through cleanly to
    /// the aggregator (no claim, no error in the claim path).
    // spec: skill-routing/unrecoverable-token-falls-through-cleanly
    #[test]
    fn unrecoverable_token_falls_through() {
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("quanta")).is_none(),
            "'quanta' must not claim as a volume command — it falls through to the aggregator"
        );
    }

    #[test]
    fn rejects_non_playback() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play radio 4")).is_none());
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("set a five minute timer"))
                .is_none()
        );
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("stop everything")).is_none());
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(PlaybackControlSkill::new().id(), "playback-control");
    }

    // spec: skill-routing/previous-claims-to-playbackcontrolskill-with-playbackaction-previous
    #[test]
    fn previous_variants() {
        assert_eq!(match_action("previous"), PlaybackAction::Previous);
        assert_eq!(match_action("previous track"), PlaybackAction::Previous);
        assert_eq!(match_action("go back"), PlaybackAction::Previous);
    }

    // spec: skill-routing/back-to-live-claims-to-playbackcontrolskill-with-playbackaction-backtolive
    #[test]
    fn back_to_live_variants() {
        assert_eq!(match_action("back to live"), PlaybackAction::BackToLive);
        assert_eq!(match_action("go live"), PlaybackAction::BackToLive);
        assert_eq!(match_action("return to live"), PlaybackAction::BackToLive);
        assert_eq!(match_action("catch up"), PlaybackAction::BackToLive);
        assert_eq!(match_action("catch up to live"), PlaybackAction::BackToLive);
    }

    /// Bare "live" must NOT claim — collides with "play live <station>" and
    /// conversational uses. The regex requires at least two words.
    // spec: skill-routing/bare-live-does-not-claim-to-playbackcontrolskill
    #[test]
    fn back_to_live_rejects_bare_live() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("live")).is_none());
        // "play live radio four" isn't a single-word match anyway; this just
        // confirms back_to_live doesn't claim it.
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("live radio four")).is_none());
    }

    // spec: skill-routing/restart-the-track-claims-to-playbackcontrolskill-with-playbackaction-restart
    // spec: skill-routing/play-again-routes-to-restart-not-to-a-content-provider-replay
    // spec: skill-routing/play-it-again-does-not-trigger-a-new-spotify-search
    #[test]
    fn restart_variants() {
        assert_eq!(match_action("restart"), PlaybackAction::Restart);
        assert_eq!(match_action("restart the track"), PlaybackAction::Restart);
        assert_eq!(match_action("restart the episode"), PlaybackAction::Restart);
        assert_eq!(
            match_action("restart the programme"),
            PlaybackAction::Restart
        );
        assert_eq!(match_action("restart track"), PlaybackAction::Restart);
        assert_eq!(
            match_action("rewind to the beginning"),
            PlaybackAction::Restart
        );
        assert_eq!(match_action("rewind to the start"), PlaybackAction::Restart);
        assert_eq!(match_action("start over"), PlaybackAction::Restart);
        assert_eq!(match_action("play again"), PlaybackAction::Restart);
        assert_eq!(match_action("play it again"), PlaybackAction::Restart);
    }

    #[test]
    fn rejects_non_playback_anchors() {
        // Anchored regexes must not fire on partial-word utterances.
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("next radio show")).is_none());
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play radio 4")).is_none());
        // `^play (?:it )?again$` must reject trailing content.
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("play again Radio 4")).is_none()
        );
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("play it again Sam")).is_none());
    }

    // §3.1 — jarvis-prefixed verbs must regex-claim regardless of whether the
    // wake-phrase strip ran upstream. These inputs arrive via /say and corpus
    // replay without the wakeword pipeline, so FILLER_LEAD_RE must handle them.
    #[test]
    fn jarvis_prefixed_stop_variants() {
        assert_eq!(match_action("Jarvis, stop."), PlaybackAction::Stop);
        assert_eq!(match_action("Jarvis stop"), PlaybackAction::Stop);
    }

    #[test]
    fn jarvis_prefixed_pause() {
        assert_eq!(match_action("jarvis pause"), PlaybackAction::Pause);
    }

    #[test]
    fn jarvis_prefixed_volume_and_next() {
        assert_eq!(match_action("jarvis louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("jarvis next"), PlaybackAction::Next);
    }

    // §3.2 — mid-utterance j-word must NOT match. The regex is anchored (^),
    // but this test guards against over-reach: "play java tutorial" starts
    // with "play", not a j-word, so it should still be rejected.
    #[test]
    fn jword_mid_utterance_does_not_match() {
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text("play java tutorial")).is_none(),
            "j-word in mid-utterance must not claim as playback-control"
        );
    }

    // §3.4 — covers specs/skill-routing/spec.md scenario "Whisper j-word
    // mishearing also strips". The wake-phrase strip's fallback branch
    // matches `j\w+`; the FILLER_LEAD_RE alternation enumerates the family
    // members so /say and corpus-replay paths produce the same normalised
    // utterance whether Whisper transcribed "jarvis" or one of its
    // routine mishearings.
    #[test]
    fn jword_whisper_mishearings() {
        assert_eq!(match_action("java pause"), PlaybackAction::Pause);
        assert_eq!(match_action("jevis louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("jericho next"), PlaybackAction::Next);
    }

    // §3.5 — covers specs/skill-routing/spec.md scenario "Wakeword path is
    // unchanged by this normalisation". On the production wakeword path
    // `wake_phrase::strip` has already removed the wake-word upstream, so
    // the per-skill normaliser sees the bare verb. The new j-word branch
    // in FILLER_LEAD_RE must be a no-op for those inputs.
    #[test]
    fn jword_strip_is_noop_when_already_stripped() {
        assert_eq!(match_action("stop"), PlaybackAction::Stop);
        assert_eq!(match_action("pause"), PlaybackAction::Pause);
        assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
    }

    // ── add-time-based-seek: regex coverage for SeekRelative ────────────

    // spec: skill-routing/rewind-5-minutes-claims-to-playbackcontrolskill-with-seekrelative-300
    #[test]
    fn seek_relative_rewind_minutes() {
        assert_eq!(
            match_action("rewind 5 minutes"),
            PlaybackAction::SeekRelative { delta_s: -300 }
        );
    }

    #[test]
    fn seek_relative_skip_forward_seconds() {
        assert_eq!(
            match_action("skip forward 30 seconds"),
            PlaybackAction::SeekRelative { delta_s: 30 }
        );
    }

    // spec: skill-routing/rewind-an-hour-claims-with-the-shared-parse-duration
    #[test]
    fn seek_relative_rewind_an_hour() {
        assert_eq!(
            match_action("rewind an hour"),
            PlaybackAction::SeekRelative { delta_s: -3600 }
        );
    }

    // spec: skill-routing/fast-forward-twenty-five-minutes-claims-with-a-number-word
    #[test]
    fn seek_relative_fast_forward_compound_word() {
        assert_eq!(
            match_action("fast forward twenty-five minutes"),
            PlaybackAction::SeekRelative { delta_s: 1500 }
        );
    }

    #[test]
    fn seek_relative_forward_alias() {
        assert_eq!(
            match_action("forward 1 minute"),
            PlaybackAction::SeekRelative { delta_s: 60 }
        );
        assert_eq!(
            match_action("skip ahead 10 seconds"),
            PlaybackAction::SeekRelative { delta_s: 10 }
        );
    }

    // spec: skill-routing/go-back-30-seconds-claims-to-playbackcontrolskill-with-seekrelative-30
    #[test]
    fn seek_relative_go_back_with_duration_routes_to_seek_not_previous() {
        assert_eq!(
            match_action("go back 30 seconds"),
            PlaybackAction::SeekRelative { delta_s: -30 }
        );
    }

    /// Bare "rewind" alone — must NOT claim. There's no canonical default
    /// (15s? 30s?), so we fall through to the aggregator.
    // spec: skill-routing/bare-rewind-does-not-claim-falls-through-to-aggregator
    #[test]
    fn seek_relative_bare_rewind_does_not_claim() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("rewind")).is_none());
    }

    /// Bare "forward" alone — must NOT claim.
    #[test]
    fn seek_relative_bare_forward_does_not_claim() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("forward")).is_none());
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("fast forward")).is_none());
    }

    /// Bare "go back" — claims as `Previous`, not seek (Previous pattern
    /// is registered first; this guards the precedence invariant).
    #[test]
    fn seek_relative_bare_go_back_claims_as_previous() {
        assert_eq!(match_action("go back"), PlaybackAction::Previous);
    }

    /// Unparseable duration — regex captures but parse_duration returns
    /// None, so the entry's handler returns None and we fall through.
    // spec: skill-routing/rewind-a-bit-does-not-claim-unparseable-duration
    #[test]
    fn seek_relative_rewind_a_bit_does_not_claim() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("rewind a bit")).is_none());
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("forward some")).is_none());
    }

    /// Jarvis-prefixed seek must claim — the wake-phrase strip lives in
    /// `normalise_utterance` and is shared with the other playback verbs.
    #[test]
    fn seek_relative_jarvis_prefixed_variants() {
        assert_eq!(
            match_action("jarvis rewind 5 minutes"),
            PlaybackAction::SeekRelative { delta_s: -300 }
        );
        assert_eq!(
            match_action("Jarvis, fast forward 30 seconds"),
            PlaybackAction::SeekRelative { delta_s: 30 }
        );
    }

    // ── add-absolute-volume-set: regex coverage for VolumeSet ────────────

    #[test]
    fn volume_set_digit_form() {
        assert_eq!(match_action("volume 7"), PlaybackAction::VolumeSet(7));
    }

    #[test]
    fn volume_set_word_form() {
        assert_eq!(match_action("volume seven"), PlaybackAction::VolumeSet(7));
    }

    #[test]
    fn volume_set_edge_zero() {
        assert_eq!(match_action("set volume 0"), PlaybackAction::VolumeSet(0));
    }

    #[test]
    fn volume_set_edge_ten() {
        assert_eq!(match_action("set volume 10"), PlaybackAction::VolumeSet(10));
    }

    // spec: playback/voice-utterance-set-the-volume-to-3-parses-to-level-3
    #[test]
    fn volume_set_set_the_volume_to_digit() {
        assert_eq!(
            match_action("set the volume to 3"),
            PlaybackAction::VolumeSet(3)
        );
    }

    #[test]
    fn volume_set_set_the_volume_to_word() {
        assert_eq!(
            match_action("set the volume to nine"),
            PlaybackAction::VolumeSet(9)
        );
    }

    #[test]
    fn volume_set_volume_to_digit() {
        assert_eq!(match_action("volume to 5"), PlaybackAction::VolumeSet(5));
    }

    #[test]
    fn volume_set_jarvis_prefixed() {
        assert_eq!(
            match_action("jarvis set volume 4"),
            PlaybackAction::VolumeSet(4)
        );
    }

    #[test]
    fn volume_set_rejects_bare_volume() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("volume")).is_none());
    }

    #[test]
    fn volume_set_rejects_volume_eleven_word() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("volume eleven")).is_none());
    }

    #[test]
    fn volume_set_rejects_volume_11_digit() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("volume 11")).is_none());
    }

    #[test]
    fn volume_set_rejects_set_volume_no_level() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("set volume")).is_none());
    }

    #[test]
    fn volume_set_rejects_set_the_volume_no_level() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("set the volume")).is_none());
    }
}
