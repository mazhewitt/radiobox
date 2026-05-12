//! BBC skill — owns live-radio + on-demand audio + search via the existing
//! Gemma LLM tool call.
//!
//! `try_match` matches live-station phrases via `intent_regex::match_command`
//! (filtered to `Command::PlayLiveRadio`). `dispatch` handles two entry
//! points:
//!
//! - **Regex match (`LiveStationMatch`)**: resolved already in `try_match`;
//!   dispatch runs `execute_resolve_and_play` concurrently with the
//!   canned-WAV confirmation TTS (`dispatch_confirmation`), preserving the
//!   legacy `execute_voice_play` latency win.
//! - **Fallthrough (`FallthroughMatch`)**: runs `radiobox_voice::intent`
//!   (the LLM). The returned `ResolvedCommand` is dispatched by variant:
//!   BBC variants (LiveStation/Audio/Search) inline; non-BBC variants
//!   (Playback/NowPlaying/Shopping/Timer/Stop) delegate to the matching
//!   skill's `dispatch_*` function — no duplication of logic.

use std::sync::LazyLock;

use radiobox_common::types::ContentType;
use radiobox_voice::resolve::resolve_station;
use radiobox_voice::skill::{
    Confirmation, FallthroughMatch, IntentVia, Skill, SkillDispatchFuture, SkillFailure,
    SkillFailureKind, SkillMatch, SkillOutcome, Utterance,
};
use radiobox_voice::{Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use regex::Regex;
use serde_json::{json, Value};

use super::shared::{chime_override_for_stop, normalise_utterance};
use super::OrchestratorContext;
use crate::canned_lookup::canned_id_for;
use crate::confirmation::{dispatch_confirmation, speak_error};
use crate::http::{
    app_error_to_skill_failure, execute_resolve_and_play, map_resolver_error_for_skill,
    play_confirmation_text, resolved_tool_name, should_unpause_after, spoken_error_message,
};
use crate::resolve;

/// Inner alternation for any station phrase. The `resolve_station` step
/// in `try_match` canonicalises whatever the regex captures (handling
/// "BBC", word-form digits, spacing).
const STATION_PHRASE_INNER: &str = r"(?:bbc )?(?:radio (?:[1-6](?: ?xtra| extra)?|one(?: ?xtra)?|two|three|four(?: extra)?|five(?: live| sports? extra)?|six)|six music|6 music|asian network|world service|1 ?xtra|one ?xtra|five live|5 live)";

static STATION_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    let s = STATION_PHRASE_INNER;
    vec![
        // "Play Radio 4", "Play 6 Music", "Play 1Xtra", "Play the World Service"
        Regex::new(&format!(r"^play (?:the )?(?P<s>{s})$")).unwrap(),
        // "Stick on Radio 2", "Put on Radio 4", "Put the World Service on",
        // "Can you put on Radio 4 please"
        Regex::new(&format!(
            r"^(?:can you )?(?:put|stick) (?:on )?(?:the )?(?P<s>{s})(?: on)?(?: please)?$"
        ))
        .unwrap(),
        // "I want to listen to 6 Music"
        Regex::new(&format!(
            r"^i (?:want to|wanna|would like to) listen to (?:the )?(?P<s>{s})$"
        ))
        .unwrap(),
        // Bare station: "Radio 4", "BBC Radio 4", "6 Music", "World Service"
        Regex::new(&format!(r"^(?P<s>{s})$")).unwrap(),
    ]
});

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

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        for re in STATION_PATTERNS.iter() {
            if let Some(caps) = re.captures(&normalised) {
                let station_phrase = caps.name("s")?.as_str();
                let canonical = resolve_station(station_phrase)?;
                return Some(SkillMatch::new(LiveStationMatch {
                    resolved: ResolvedCommand {
                        playable: ResolvedPlayable::LiveStation(canonical.to_string()),
                        heard_text: utt.text.trim().to_string(),
                    },
                }));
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
            let (resolved, via) = if m.is::<LiveStationMatch>() {
                let m: LiveStationMatch = m
                    .downcast::<LiveStationMatch>()
                    .map_err(|_| unreachable_payload())
                    .expect("already checked is::<LiveStationMatch>");
                (m.resolved, IntentVia::Regex)
            } else if let Ok(ft) = m.downcast::<FallthroughMatch>() {
                let resolved = resolve_via_llm(ft.utterance).await.map_err(|err| {
                    let kind = classify_voice_error(&err);
                    SkillFailure::new(kind, err.to_string())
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

async fn resolve_via_llm(utt: Utterance) -> anyhow::Result<ResolvedCommand> {
    // Prefer transcript over audio. When both are present we send both
    // (text as primary signal, audio as a disambiguation channel for
    // ASR mistranscriptions like "oat milk" → "out of milk"). Audio-only
    // is the fallback for ASR-disabled or ASR-failure hosts.
    let text = (!utt.text.trim().is_empty()).then(|| utt.text);
    let input = Input {
        text,
        audio: utt.audio,
    };
    let cfg = VoiceConfig::default();
    radiobox_voice::intent(input, &cfg).await
}

/// Dispatch a `ResolvedCommand` arriving from either BbcSkill's regex
/// match (LiveStation) or its LLM fallthrough (any variant). BBC variants
/// are handled inline; non-BBC variants delegate to the matching skill's
/// `dispatch_*` function so the logic lives in one place per skill.
async fn dispatch_resolved(
    ctx: &OrchestratorContext,
    resolved: ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(outcome) = chime_override_for_stop(ctx, &resolved).await {
        return Ok(outcome);
    }

    match &resolved.playable {
        ResolvedPlayable::LiveStation(_) => dispatch_live_station(ctx, &resolved, via).await,
        ResolvedPlayable::Audio(_) => dispatch_audio(ctx, &resolved, via).await,
        ResolvedPlayable::Search(_) => dispatch_search(ctx, &resolved, via).await,
        ResolvedPlayable::Playback(_) => {
            super::playback_control::dispatch_playback(ctx, &resolved, via).await
        }
        ResolvedPlayable::NowPlaying => {
            super::now_playing::dispatch_now_playing(ctx, &resolved, via).await
        }
        ResolvedPlayable::AddToShoppingList(_) => {
            super::shopping_list::dispatch_shopping_list(ctx, &resolved, via).await
        }
        ResolvedPlayable::StartTimer { .. }
        | ResolvedPlayable::CancelTimer
        | ResolvedPlayable::PauseTimer
        | ResolvedPlayable::ResumeTimer
        | ResolvedPlayable::ExtendTimer { .. }
        | ResolvedPlayable::QueryTimer => {
            super::timer::dispatch_timer(ctx, &resolved, via).await
        }
        ResolvedPlayable::StopEverything => {
            super::stop_everything::dispatch_stop_everything(ctx, &resolved, via).await
        }
    }
}

async fn dispatch_live_station(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let id = match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => id.clone(),
        _ => unreachable!(),
    };
    let confirmation_text = play_confirmation_text(&resolved.playable);
    let canned_hint = canned_id_for(&confirmation_text);

    // Concurrent confirmation + resolver (canned WAV via satellite POST
    // races against /play). Matches execute_voice_play's structured-
    // concurrency choreography.
    let (play_result, tts) = tokio::join!(
        execute_resolve_and_play(
            &ctx.state,
            "play_live_radio",
            ContentType::LiveRadio,
            &id,
            Some(resolved.heard_text.clone()),
        ),
        dispatch_confirmation(&ctx.state, &confirmation_text),
    );

    let mut result = play_result.map_err(app_error_to_skill_failure)?;
    if let Some(tts) = tts {
        attach_tts(&mut result, tts);
    }

    Ok(SkillOutcome {
        via,
        tool: Some("play_live_radio".to_string()),
        result,
        confirmation: confirmation_hint(confirmation_text, canned_hint),
        activation_args: json!({ "station": id }),
        should_unpause_after: should_unpause_after(&resolved.playable),
    })
}

async fn dispatch_audio(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let name = match &resolved.playable {
        ResolvedPlayable::Audio(name) => name.clone(),
        _ => unreachable!(),
    };
    // Deferred: resolve + play first, only speak the confirmation if play
    // succeeded. On failure, speak the kind-specific error (post_listen
    // does that via failure.speak_error_on_failure).
    let play_result = execute_resolve_and_play(
        &ctx.state,
        "play_audio",
        ContentType::Audio,
        &name,
        Some(resolved.heard_text.clone()),
    )
    .await;

    match play_result {
        Ok(mut result) => {
            let confirmation_text = play_confirmation_text(&resolved.playable);
            let canned_hint = canned_id_for(&confirmation_text);
            let tts = dispatch_confirmation(&ctx.state, &confirmation_text).await;
            if let Some(tts) = tts {
                attach_tts(&mut result, tts);
            }
            Ok(SkillOutcome {
                via,
                tool: Some("play_audio".to_string()),
                result,
                confirmation: confirmation_hint(confirmation_text, canned_hint),
                activation_args: json!({ "name": name }),
                should_unpause_after: should_unpause_after(&resolved.playable),
            })
        }
        Err(source) => {
            // Speak the kind-specific error TTS now; failure carries the
            // already-spoken flag so post_listen doesn't double-speak.
            let _ = speak_error(&ctx.state, spoken_error_message(&source)).await;
            let mut failure = app_error_to_skill_failure(source);
            failure.speak_error_on_failure = false;
            Err(failure)
        }
    }
}

async fn dispatch_search(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let query = match &resolved.playable {
        ResolvedPlayable::Search(query) => query.clone(),
        _ => unreachable!(),
    };
    let confirmation_text = format!("I found BBC Sounds results for {query}");

    // Concurrent confirmation + search.
    let (search_result, tts) = tokio::join!(
        resolve::search(ctx.state.config.as_ref(), &query),
        dispatch_confirmation(&ctx.state, &confirmation_text),
    );

    let snapshot = search_result
        .map_err(|err| map_resolver_error_for_skill("search_bbc_sounds", err.to_string()))?;

    let lines: Vec<&str> = snapshot
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    let mut result = json!({
        "heard_text": resolved.heard_text,
        "query": query,
        "results": lines,
        "snapshot": snapshot,
    });
    if let Some(tts) = tts {
        attach_tts(&mut result, tts);
    }

    Ok(SkillOutcome {
        via,
        tool: Some("search_bbc_sounds".to_string()),
        result,
        confirmation: None,
        activation_args: json!({ "query": query }),
        should_unpause_after: should_unpause_after(&resolved.playable),
    })
}

fn attach_tts(result: &mut Value, tts: crate::tts::TtsDiagnostic) {
    let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
    if let Value::Object(map) = result {
        map.insert("tts".to_string(), diag);
    }
}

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

fn unreachable_payload() -> SkillFailure {
    SkillFailure::new(
        SkillFailureKind::Internal,
        "downcast failed after is::<>() check",
    )
}

fn classify_voice_error(err: &anyhow::Error) -> SkillFailureKind {
    use radiobox_voice::VoiceError;
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        match voice_error {
            VoiceError::OllamaUnreachable { .. } => SkillFailureKind::OllamaUnreachable,
            _ => SkillFailureKind::Internal,
        }
    } else {
        SkillFailureKind::Internal
    }
}

/// Re-export for tests. The `resolved_tool_name` helper used to live in
/// http.rs; kept here so test code that imports `BbcSkill::*` can use it.
#[allow(dead_code)]
fn _tool_name(r: &ResolvedCommand) -> &'static str {
    resolved_tool_name(r)
}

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
        let bogus = SkillMatch::new(42u32);
        let err = skill.dispatch(&ctx, bogus).await.expect_err("should fail");
        assert_eq!(err.kind, SkillFailureKind::Internal);
        assert!(err.message.contains("unknown SkillMatch payload"));
    }
}
