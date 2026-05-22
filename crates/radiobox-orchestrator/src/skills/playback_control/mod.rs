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
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::{json, Value};

use super::shared::{chime_override_for_stop, normalise_utterance};
use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::{app_error_to_skill_failure, execute_playback_control};
use crate::spotify::Provider;

mod back_to_live;
mod pause_resume_stop;
mod restart;
mod skip;
#[cfg(test)]
mod tests_common;
mod volume;

struct PlaybackPattern {
    regex: Regex,
    action: PlaybackAction,
}

static PLAYBACK_PATTERNS: LazyLock<Vec<PlaybackPattern>> = LazyLock::new(|| {
    let mk = |re: &str, action: PlaybackAction| PlaybackPattern {
        regex: Regex::new(re).unwrap(),
        action,
    };
    vec![
        // `bye` is a common ASR mishearing of "stop" after the wake
        // phrase strips ("hey jarvis, stop" → ASR sometimes hears
        // "bye!" → normalise → "bye"). Map it to stop so the user's
        // intent lands even when ASR is shaky on that token.
        mk(r"^(?:stop|bye)$", PlaybackAction::Stop),
        mk(r"^pause$", PlaybackAction::Pause),
        mk(r"^resume$", PlaybackAction::Resume),
        mk(r"^(?:next|skip)$", PlaybackAction::Next),
        mk(
            r"^(?:louder|turn (?:it|that) up|volume up)$",
            PlaybackAction::VolumeUp,
        ),
        mk(
            r"^(?:quieter|turn (?:it|that) down|volume down)$",
            PlaybackAction::VolumeDown,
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
    ]
});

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
            if entry.regex.is_match(&normalised) {
                return Some(ResolvedCommand {
                    playable: ResolvedPlayable::Playback(entry.action),
                    heard_text: utt.text.trim().to_string(),
                });
            }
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
/// fully anchored, so this earlier slot cannot accidentally claim
/// content-provider utterances.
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
    let provider = *ctx.state.current_provider.read().await;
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

    let (request_action, confirmation_text) = match action {
        PlaybackAction::Pause => (PlaybackControlRequestAction::Pause, "Paused"),
        PlaybackAction::Resume => (PlaybackControlRequestAction::Resume, "Resumed playback"),
        PlaybackAction::Stop => (PlaybackControlRequestAction::Stop, "Stopped"),
        // All other variants are handled above — this arm is exhaustive for the
        // compiler but should never be reached at runtime.
        PlaybackAction::Next
        | PlaybackAction::Previous
        | PlaybackAction::Restart
        | PlaybackAction::BackToLive
        | PlaybackAction::VolumeUp
        | PlaybackAction::VolumeDown => unreachable!(),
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
            ctx.state.listen_window.note_user_stopped().await;
        }
        PlaybackControlRequestAction::Resume => {
            ctx.state
                .listen_window
                .note_provider_playing(Provider::Bbc)
                .await;
        }
        _ => {}
    }

    Ok(SkillOutcome {
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
    })
}

pub(super) fn playback_action_name(action: PlaybackAction) -> &'static str {
    match action {
        PlaybackAction::Pause => "pause",
        PlaybackAction::Resume => "resume",
        PlaybackAction::Stop => "stop",
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
        PlaybackAction::Restart => "restart",
        PlaybackAction::BackToLive => "back_to_live",
        PlaybackAction::VolumeUp => "volume_up",
        PlaybackAction::VolumeDown => "volume_down",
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

    #[test]
    fn next_louder_quieter() {
        assert_eq!(match_action("next"), PlaybackAction::Next);
        assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
        assert_eq!(match_action("quieter"), PlaybackAction::VolumeDown);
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

    #[test]
    fn previous_variants() {
        assert_eq!(match_action("previous"), PlaybackAction::Previous);
        assert_eq!(match_action("previous track"), PlaybackAction::Previous);
        assert_eq!(match_action("go back"), PlaybackAction::Previous);
    }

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
    #[test]
    fn back_to_live_rejects_bare_live() {
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("live")).is_none());
        // "play live radio four" isn't a single-word match anyway; this just
        // confirms back_to_live doesn't claim it.
        assert!(PlaybackControlSkill::match_regex(&Utterance::text("live radio four")).is_none());
    }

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
}
