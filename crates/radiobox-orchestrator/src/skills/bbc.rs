//! BBC skill — owns live-radio + on-demand audio + search via the existing
//! Gemma LLM tool call.
//!
//! Status: **shadow implementation** (S2 §3).
//!
//! This module exists to lock the trait shape and lets the router exercise
//! the BBC path in isolation. It is NOT yet wired into `post_listen` /
//! `post_say` — that rewire is task §4.7 in the openspec change, where every
//! skill migrates and the router takes over the full LLM path in one place
//! (so the `AppError → SkillOutcome` adapter only has to be designed once,
//! rather than building it twice).
//!
//! Behaviour: dispatch delegates to `http::execute_voice_resolved_command`,
//! preserving the existing canned-confirm-from-inside-dispatch path. The
//! design's §3.2 ("stop calling dispatch_confirmation from inside dispatch —
//! the router does it") lands with the §4.7 rewire — until then, BbcSkill's
//! dispatch keeps the existing TTS choreography to avoid a double-spoken
//! confirmation when the production code path bypasses the router.

use std::pin::Pin;

use radiobox_voice::skill::{
    Confirmation, FallthroughMatch, IntentVia, Skill, SkillDispatchFuture, SkillFailure,
    SkillFailureKind, SkillMatch, SkillOutcome, Utterance,
};
use radiobox_voice::{
    resolve::resolve as resolve_command, Command, Input, ResolvedCommand, ResolvedPlayable,
    VoiceConfig,
};
use serde_json::{json, Value};

use super::OrchestratorContext;
use crate::canned_lookup::canned_id_for;
use crate::http::{execute_voice_resolved_command, play_confirmation_text};
use crate::intent_regex;

/// Captured payload from `try_match`: the regex resolved a station already.
#[derive(Debug, Clone)]
pub struct LiveStationMatch {
    pub resolved: ResolvedCommand,
}

pub struct BbcSkill {
    id: &'static str,
}

impl BbcSkill {
    pub fn new() -> Self {
        Self { id: "bbc" }
    }
}

impl Default for BbcSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill<OrchestratorContext> for BbcSkill {
    fn id(&self) -> &'static str {
        self.id
    }

    /// Match a live-station utterance via the existing closed-vocab regex,
    /// filtered to `Command::PlayLiveRadio` only. The timer / playback /
    /// stop variants are not BBC concerns — those will migrate to their
    /// own skills in §4.
    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.is_empty() {
            return None;
        }
        let cmd = intent_regex::match_command(&utt.text)?;
        if !matches!(cmd, Command::PlayLiveRadio { .. }) {
            return None;
        }
        let resolved = resolve_command(cmd).ok()?;
        Some(SkillMatch::new(LiveStationMatch { resolved }))
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        Box::pin(async move {
            // Two entry points: the live-station regex matched (we have a
            // ResolvedCommand already and skip the LLM), or we're the
            // fallthrough and need to run the LLM.
            let (resolved, via) = if m.is::<LiveStationMatch>() {
                let m: LiveStationMatch = m
                    .downcast::<LiveStationMatch>()
                    .map_err(|_| unreachable_payload())
                    .expect("already checked is::<LiveStationMatch>");
                (m.resolved, IntentVia::Regex)
            } else if let Ok(ft) = m.downcast::<FallthroughMatch>() {
                let resolved = resolve_via_llm(ft.utterance).await.map_err(|err| {
                    SkillFailure::new(SkillFailureKind::Internal, err.to_string())
                        .with_tool("voice_intent")
                })?;
                (resolved, IntentVia::Llm)
            } else {
                return Err(SkillFailure::new(
                    SkillFailureKind::Internal,
                    "BbcSkill received an unknown SkillMatch payload",
                ));
            };

            dispatch_resolved(ctx, resolved, via).await
        })
    }
}

fn unreachable_payload() -> SkillFailure {
    SkillFailure::new(
        SkillFailureKind::Internal,
        "downcast failed after is::<>() check",
    )
}

async fn resolve_via_llm(utt: Utterance) -> anyhow::Result<ResolvedCommand> {
    let input = if let Some(audio) = utt.audio {
        Input::Audio(audio)
    } else {
        Input::Text(utt.text)
    };
    let cfg = VoiceConfig::default();
    radiobox_voice::intent(input, &cfg).await
}

async fn dispatch_resolved(
    ctx: &OrchestratorContext,
    resolved: ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let activation_args = activation_args_for(&resolved);
    let confirmation_text = play_confirmation_text(&resolved.playable);
    let canned_hint = canned_id_for(&confirmation_text);

    // SHADOW IMPL: delegate to the existing dispatcher, which still runs
    // dispatch_confirmation internally. When §4.7 rewires post_listen,
    // execute_voice_resolved_command stops calling dispatch_confirmation
    // and the router runs it on outcome.confirmation here instead.
    let result = execute_voice_resolved_command(&ctx.state, &resolved).await;

    match result {
        Ok(value) => Ok(SkillOutcome {
            via,
            result: value,
            // None for now: the existing dispatcher already spoke. The
            // hint below carries the canned-id contract the router will
            // honour once it owns the dispatch.
            confirmation: confirmation_hint(confirmation_text, canned_hint),
            activation_args,
        }),
        Err(err) => {
            let mut failure = crate::http::app_error_to_skill_failure(err.source);
            failure.speak_error_on_failure = err.speak_error_on_failure;
            Err(failure)
        }
    }
}

/// Build a `Confirmation` hint for the router to honour post-§4.7. Today
/// the wrapped dispatcher speaks; this field is informational until the
/// rewire lands.
fn confirmation_hint(text: String, canned_id_hint: Option<&'static str>) -> Option<Confirmation> {
    if text.is_empty() {
        None
    } else {
        Some(Confirmation {
            text,
            canned_id_hint,
        })
    }
}

fn activation_args_for(resolved: &ResolvedCommand) -> Value {
    use radiobox_voice::PlaybackAction;
    match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => json!({ "station": id }),
        ResolvedPlayable::Audio(name) => json!({ "name": name }),
        ResolvedPlayable::Search(query) => json!({ "query": query }),
        ResolvedPlayable::Playback(action) => {
            let s = match action {
                PlaybackAction::Pause => "pause",
                PlaybackAction::Resume => "resume",
                PlaybackAction::Stop => "stop",
                PlaybackAction::VolumeUp => "volume_up",
                PlaybackAction::VolumeDown => "volume_down",
                PlaybackAction::Next => "next",
                PlaybackAction::Previous => "previous",
            };
            json!({ "action": s })
        }
        ResolvedPlayable::NowPlaying => json!({}),
        ResolvedPlayable::AddToShoppingList(item) => json!({ "item": item }),
        ResolvedPlayable::StartTimer { duration_secs } => json!({ "duration_secs": duration_secs }),
        ResolvedPlayable::CancelTimer => json!({}),
        ResolvedPlayable::PauseTimer => json!({}),
        ResolvedPlayable::ResumeTimer => json!({}),
        ResolvedPlayable::ExtendTimer { delta_secs } => json!({ "delta_secs": delta_secs }),
        ResolvedPlayable::QueryTimer => json!({}),
        ResolvedPlayable::StopEverything => json!({}),
    }
}

// Silence unused-import warning when `Pin` is referenced only via
// `SkillDispatchFuture` (which is `Pin<Box<...>>`).
#[allow(dead_code)]
fn _pin_keepalive(_: Pin<Box<()>>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AsrFallback, Config};
    use crate::server::ServerState;

    fn test_ctx() -> OrchestratorContext {
        let cfg = Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: true,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            timer_state_path: std::env::temp_dir()
                .join(format!("radiobox-bbc-test-{}.json", uuid::Uuid::new_v4())),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: AsrFallback::GemmaAudio,
            activations_enabled: false,
            activations_dir: std::env::temp_dir()
                .join(format!("radiobox-bbc-test-act-{}", uuid::Uuid::new_v4())),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
        };
        OrchestratorContext::new(ServerState::new(cfg).unwrap())
    }

    #[test]
    fn try_match_recognises_live_station_phrase() {
        let skill = BbcSkill::new();
        let m = skill
            .try_match(&Utterance::text("play radio 4"))
            .expect("regex should match");
        let payload = m
            .downcast_ref::<LiveStationMatch>()
            .expect("expected LiveStationMatch payload");
        assert!(matches!(
            payload.resolved.playable,
            ResolvedPlayable::LiveStation(_)
        ));
    }

    #[test]
    fn try_match_rejects_non_bbc_closed_vocab() {
        let skill = BbcSkill::new();
        assert!(skill
            .try_match(&Utterance::text("set a five minute timer"))
            .is_none());
        assert!(skill.try_match(&Utterance::text("pause")).is_none());
        assert!(skill.try_match(&Utterance::text("stop everything")).is_none());
    }

    #[test]
    fn try_match_returns_none_on_empty_text() {
        let skill = BbcSkill::new();
        assert!(skill.try_match(&Utterance::default()).is_none());
    }

    #[test]
    fn skill_id_is_bbc() {
        assert_eq!(BbcSkill::new().id(), "bbc");
    }

    #[tokio::test]
    async fn dispatch_unknown_payload_returns_internal_failure() {
        let skill = BbcSkill::new();
        let ctx = test_ctx();
        // A SkillMatch holding a payload type neither BbcSkill nor the
        // router expects — dispatch must return a SkillFailure rather
        // than panic.
        let bogus = SkillMatch::new(42u32);
        let err = skill.dispatch(&ctx, bogus).await.expect_err("should fail");
        assert_eq!(err.kind, SkillFailureKind::Internal);
        assert!(err.message.contains("unknown SkillMatch payload"));
    }
}
