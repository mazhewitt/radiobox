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
mod skip_resume_tests;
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
        mk(
            r"^(?:(?:next|skip)(?: (?:(?:this|that|the|a) )?(?:song|track|tune))?|skip (?:it|this|some))(?: please)?$",
            PlaybackAction::Next,
        ),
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
            r"^(?:previous|(?:previous|last) (?:song|track|tune)|go back(?: a (?:song|track))?)(?: please)?$",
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
        let action = Self::match_normalised(&normalised)
            .or_else(|| Self::match_normalised(stray_play_volume_remainder(&normalised)?))?;
        Some(ResolvedCommand {
            playable: ResolvedPlayable::Playback(action),
            heard_text: utt.text.trim().to_string(),
        })
    }

    fn match_normalised(normalised: &str) -> Option<PlaybackAction> {
        for entry in PLAYBACK_PATTERNS.iter() {
            let Some(caps) = entry.regex.captures(normalised) else {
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
            return Some(action);
        }
        None
    }
}

/// ASR sometimes hears "volume seven" as "play volume 7"
/// (.scratch/asr-initial-prompt-play-bias/02). For `play volume …` /
/// `play set volume …`, return the utterance without the stray "play" so the
/// existing anchored volume patterns decide (only volume patterns begin
/// "volume" / "set volume"), so "play volume 4 by black sabbath" still falls
/// through.
fn stray_play_volume_remainder(normalised: &str) -> Option<&str> {
    let rest = normalised.strip_prefix("play ")?;
    (rest.starts_with("volume ") || rest.starts_with("set volume ")).then_some(rest)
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
    if matches!(resolved.playable, ResolvedPlayable::Playback(PlaybackAction::Stop)) {
        crate::skills::shopping_item_gate::spoken_stop(ctx);
    }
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
mod tests;
