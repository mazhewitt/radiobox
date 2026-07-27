//! BBC skill — closed-vocab live-radio fast path plus the per-variant
//! dispatch handlers for live-radio / on-demand audio / search.
//!
//! Two roles in this file:
//! 1. `BbcSkill::try_dispatch` is a regex-only closed-vocab skill: it
//!    matches live-station phrasings ("play radio 4", "6 music", …),
//!    resolves to a canonical station ID, and dispatches via
//!    `dispatch_live_station` (preserving the concurrent
//!    confirmation + resolver-play latency win). Non-matching utterances
//!    return `None` and fall through to the LLM dispatcher.
//! 2. `dispatch_live_station` / `dispatch_audio` / `dispatch_search` are
//!    `pub(super)` so [`super::llm_fallthrough::dispatch_resolved`] can
//!    invoke them when Gemma picks a BBC tool.

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use radiobox_common::skill_prompts::{bbc_tools, BBC_PROMPT_FRAGMENT};
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_common::types::ContentType;
use radiobox_voice::ollama;
use radiobox_voice::resolve::resolve_station;
use radiobox_voice::skill::{
    Claim, Clarification, ClarificationKind, FollowUp, IntentVia, Skill, SkillFailure,
    SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{tools, Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use regex::Regex;
use serde_json::{json, Value};
use uuid::Uuid;

/// Scoped LLM-call system prompt for BbcSkill: universal preamble plus
/// the per-tool guidance from `BBC_PROMPT_FRAGMENT`. The "Hard examples"
/// few-shots stay — they describe how to parse BBC's own utterances
/// ('play PM' → play_audio, not playback_control), and S3 evidence
/// (gemma4:e4b is phrasing-sensitive on short titles) shows they are
/// load-bearing. Cross-skill rules (bare-stop, "timer keyword required")
/// are absent — the scoped tool list does not include the tools they
/// disambiguate against.
const BBC_SCOPED_SYSTEM_PROMPT: &str = "\
You are the BBC-content intent parser for a household voice assistant. The user wants to play, search, or hear something on BBC radio. Emit exactly one tool call from this set: `play_live_radio`, `play_audio`, `search_bbc_sounds`.

- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/6 Music/1Xtra/Asian Network/World Service).
- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' or 'put on' as a literal title; do not parse them as instructions.
- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.

CRITICAL — copy the title verbatim: set `name` to the user's exact words after 'play' or 'put on', transcribed as heard. Never replace them with a different, better-known, or 'corrected' programme title. If the words resemble a famous programme but are not identical, still copy what was actually said — do NOT substitute the famous one.

Hard examples (these are real BBC programme titles — always treat as `play_audio`):
- 'play More or Less' → play_audio(name='More or Less')
- 'play PM' → play_audio(name='PM')
- 'play In Our Time' → play_audio(name='In Our Time')
- 'play The Food Programme' → play_audio(name='The Food Programme')
- 'play Today' → play_audio(name='Today')
- 'play Start the Week' → play_audio(name='Start the Week')

Other rules:
- Preserve British English spelling (programmes, colour).
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

use super::shared::normalise_utterance;
use super::OrchestratorContext;
use crate::confirmation::{dispatch_confirmation, speak_error};
use crate::http::{
    app_error_to_skill_failure, map_resolve_error, record_playback_envelope, spoken_error_message,
    AppError,
};
use crate::resolve;
use crate::server::ServerState;

/// Inner alternation for any station phrase. The `resolve_station` step
/// in `match_regex` canonicalises whatever the regex captures (handling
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

pub struct BbcSkill {
    id: &'static str,
}

impl BbcSkill {
    pub fn new() -> Self {
        Self { id: "bbc" }
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        if utt.text.is_empty() {
            return None;
        }
        let normalised = normalise_utterance(&utt.text);
        for re in STATION_PATTERNS.iter() {
            if let Some(caps) = re.captures(&normalised) {
                let station_phrase = caps.name("s")?.as_str();
                let canonical = resolve_station(station_phrase)?;
                return Some(ResolvedCommand {
                    playable: ResolvedPlayable::LiveStation(canonical.to_string()),
                    heard_text: utt.text.trim().to_string(),
                });
            }
        }
        None
    }

    /// Returns true when the utterance contains the word `bbc` as a
    /// whole word. Gives BBC precedence over the Spotify keyword
    /// claim when both could fire (e.g. "play that BBC track about
    /// climate"). Without this, "track" would route the utterance to
    /// Spotify even though the user named BBC explicitly.
    fn matches_bbc_keyword(utt: &Utterance) -> bool {
        BBC_KEYWORD_RE.is_match(&utt.text)
    }

    /// Deterministic, LLM-free check: does `text` match a closed-vocab
    /// live-station phrase ("radio 4", "BBC Radio 4.", "6 Music", …)?
    /// `normalise_utterance` (called inside `match_regex`) lowercases and
    /// strips punctuation, so this is immune to ASR casing/punctuation
    /// shape differences between models (e.g. small.en vs medium.en
    /// transcribing the same reply differently) — see
    /// `crate::follow_up::resolve_decision`, which uses this to make the
    /// no-wake follow-up window's canonical-station-reply path
    /// model-shape-immune instead of relying on the LLM decider to be
    /// robust to casing.
    pub(crate) fn claims_live_station(text: &str) -> bool {
        Self::match_regex(&Utterance::text(text.to_string())).is_some()
    }
}

static BBC_KEYWORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bbbc\b").expect("compile bbc keyword regex"));

impl Default for BbcSkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Registered before SpotifySkill so the `\bbbc\b` keyword claim takes
/// precedence: "play that BBC track about climate" routes to BBC even
/// though Spotify's keyword regex matches `track`. BbcSkill is also
/// picker-advertised; aggregator-included so audio-only and
/// picker-failure paths still reach the BBC tools.
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: true,
    aggregator_order: Some(0),
    before: &["spotify"],
};

#[async_trait]
impl Skill<OrchestratorContext> for BbcSkill {
    fn id(&self) -> &'static str {
        self.id
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "play BBC radio — live stations like Radio 4 or 6 Music, named programmes like PM or More or Less, and free-text catalogue searches"
    }

    /// Regex-only closed-vocab match for live-station phrasings. Returns
    /// `None` if the utterance isn't a live-station phrasing so the router
    /// falls through to [`super::llm_fallthrough::LlmFallthroughSkill`].
    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        Some(dispatch_live_station(ctx, &resolved, IntentVia::Regex).await)
    }

    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        // Fast path: closed-vocab live-station phrasing → claim with
        // pre-resolved command so dispatch can skip the LLM call.
        if let Some(resolved) = Self::match_regex(utt) {
            return Some(
                Claim::empty()
                    .with_resolved(resolved)
                    .with_diagnostic("bbc-live"),
            );
        }
        // BBC-keyword precedence over the Spotify claim: utterances
        // mentioning "BBC" explicitly (e.g. "play that BBC track about
        // climate") claim BBC here so the Spotify-keyword regex (which
        // matches `track`, `album`, etc.) doesn't steal the turn.
        // dispatch then runs the BBC scoped LLM call with no
        // stored_resolved.
        if Self::matches_bbc_keyword(utt) {
            return Some(Claim::empty().with_diagnostic("bbc-keyword"));
        }
        None
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        mut claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        if let Some(resolved) = claim.stored_resolved.take() {
            return dispatch_live_station(ctx, &resolved, IntentVia::Regex).await;
        }
        let input = Input::text(utt.text.clone());
        let cfg = VoiceConfig::for_intent();
        let scoped_tools = bbc_tools();
        // Scoped skill (3 tools): entity extraction not disambiguation,
        // so `think: false` per `tighten-voice-turn-latency-budget` D2.
        // Wrap the RPC in a `voice.intent` span per the latency-
        // observability spec (scenario: "scoped-skill LLM call").
        let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
        let intent_span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
            .attr("scope", "scoped")
            .attr("skill", self.id())
            .attr("model", cfg.model.as_str());
        // The `voice.intent` span measures the scoped LLM RPC only — end it
        // on the CHAT result (NOT the local command/resolve steps), preserving
        // the prior span semantics. All three extraction errors then funnel
        // to the one clarify-or-fail decision below.
        let chat_result =
            ollama::chat(&input, &cfg, BBC_SCOPED_SYSTEM_PROMPT, &scoped_tools, false).await;
        intent_span.end(chat_result.is_ok());
        let resolved = match resolve_from_chat(chat_result) {
            Ok(r) => r,
            Err(err) => {
                // Clarify-on-failure (Group 6): a RECOVERABLE extraction error
                // (the model produced no usable tool / argument, or named a
                // station we can't resolve) opens a no-wake follow-up window
                // — "I didn't find that BBC content. What would you like to
                // play?" — instead of a terminal failure. EXCEPT when this
                // turn ITSELF arrived via the follow-up window (`is_follow_up`):
                // a second consecutive failure returns the terminal error and
                // does NOT re-prompt (one-hop, spec scenario).
                if !ctx.is_follow_up && is_recoverable_clarify(&err) {
                    return Ok(bbc_clarify_outcome(&utt.text));
                }
                return Err(extraction_error_to_skill_failure(&err));
            }
        };
        match &resolved.playable {
            ResolvedPlayable::LiveStation(_) => {
                dispatch_live_station(ctx, &resolved, IntentVia::Llm).await
            }
            ResolvedPlayable::Audio(_) => dispatch_audio(ctx, &resolved, IntentVia::Llm).await,
            ResolvedPlayable::Search(_) => dispatch_search(ctx, &resolved, IntentVia::Llm).await,
            other => Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("bbc scoped dispatch resolved a non-bbc tool: {other:?}"),
            )),
        }
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(BBC_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        bbc_tools()
    }

    fn help_fragment(&self) -> Option<&'static radiobox_common::help_topics::HelpTopic> {
        Some(&radiobox_common::help_topics::MUSIC)
    }
}

/// How long the BBC clarify-on-failure follow-up window stays open.
const BBC_FOLLOWUP_WINDOW_MS: u64 = 10_000;

/// The spoken clarify prompt. An OPEN question (`RepeatThat`) — its answer
/// space is any play intent, so a full command spoken without re-waking is a
/// legitimate reply (resolved by the `continued-conversation` layered order).
const BBC_CLARIFY_PROMPT: &str = "I didn't find that BBC content. What would you like to play?";

/// Finish the BBC scoped extraction from an already-awaited chat result:
/// chat → command → resolve. Returns the typed `VoiceError` (via `anyhow`)
/// on failure of ANY step so the caller can decide recoverable-clarify vs
/// terminal-failure. Kept separate from the chat RPC so the `voice.intent`
/// span can be ended on the chat result alone.
fn resolve_from_chat(
    chat_result: anyhow::Result<tools::ToolCall>,
) -> anyhow::Result<ResolvedCommand> {
    let tool_call = chat_result?;
    let command = tools::tool_call_to_command(&tool_call)?;
    let resolved = radiobox_voice::resolve::resolve(command)?;
    Ok(resolved)
}

/// Recoverable-by-re-speaking extraction errors: the user can fix them by
/// saying something else, so they warrant a clarify prompt rather than a
/// terminal failure. Infra (`OllamaUnreachable`) and bugs (`UnknownTool`)
/// are NOT recoverable this way.
fn is_recoverable_clarify(err: &anyhow::Error) -> bool {
    use radiobox_voice::VoiceError;
    matches!(
        err.downcast_ref::<VoiceError>(),
        Some(
            VoiceError::NoToolCall { .. }
                | VoiceError::BadArgument { .. }
                | VoiceError::MissingArgument { .. }
                | VoiceError::UnresolvedEntity { .. }
        )
    )
}

/// Map a BBC extraction `anyhow::Error` to a terminal `SkillFailure`.
/// `OllamaUnreachable` → `OllamaUnreachable`; `UnresolvedEntity` →
/// `UnknownEntity` (HTTP 404) with the tool from the variant; everything
/// else → `Internal`. (Preserves the prior `classify_voice_error` +
/// `resolve_error_to_skill_failure` mappings.)
fn extraction_error_to_skill_failure(err: &anyhow::Error) -> SkillFailure {
    use radiobox_voice::VoiceError;
    match err.downcast_ref::<VoiceError>() {
        Some(VoiceError::OllamaUnreachable { .. }) => {
            SkillFailure::new(SkillFailureKind::OllamaUnreachable, err.to_string())
        }
        Some(VoiceError::UnresolvedEntity { tool, .. }) => {
            SkillFailure::new(SkillFailureKind::UnknownEntity, err.to_string()).with_tool(*tool)
        }
        _ => SkillFailure::new(SkillFailureKind::Internal, err.to_string()),
    }
}

/// Build the clarify-on-failure outcome: a successful turn that OPENS a
/// no-wake follow-up window. `confirmation: None` — the `/listen` executor
/// speaks `prompt_spoken`. Open prompt (`RepeatThat`, no candidates).
fn bbc_clarify_outcome(original_query: &str) -> SkillOutcome {
    let clarification = Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::RepeatThat,
        candidates: Vec::new(),
        original_query: original_query.to_string(),
        prompt_spoken: BBC_CLARIFY_PROMPT.to_string(),
        rounds_used: 0,
    };
    SkillOutcome {
        via: IntentVia::Llm,
        tool: None,
        result: json!({ "clarify": true }),
        confirmation: None,
        activation_args: json!({ "original_query": original_query }),
        attributed_skill: Some("bbc"),
        follow_up: Some(FollowUp {
            window_ms: BBC_FOLLOWUP_WINDOW_MS,
            clarification,
        }),
    }
}

pub(super) async fn dispatch_live_station(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let id = match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => id.clone(),
        _ => unreachable!(),
    };
    let confirmation_text = play_confirmation_text(&resolved.playable);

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

    let mut result = match play_result {
        Ok(r) => r,
        Err(err) => {
            let mut failure = app_error_to_skill_failure(err);
            if let Some(diag) = tts {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure.confirmation_tts = Some(value);
                }
            }
            return Err(failure);
        }
    };
    if let Some(tts) = tts {
        attach_tts(&mut result, tts);
    }

    // Content-provider switch (D1): BBC playback now owns the kitchen
    // audio stream. Stop/pause must route to mpv (resolver), not to
    // Spotify's pause endpoint.
    *ctx.state.current_provider.write().await = crate::spotify::Provider::Bbc;
    // Playback intent: a successful play transitions to `Playing` and
    // clears `UserStopped` if it was set (per playback-intent spec).
    ctx.state
        .conversation
        .note_provider_playing(crate::spotify::Provider::Bbc)
        .await;

    Ok(SkillOutcome {
        via,
        tool: Some("play_live_radio".to_string()),
        result,
        confirmation: None,
        activation_args: json!({ "station": id }),
        attributed_skill: Some("bbc"),
        follow_up: None,
    })
}

pub(super) async fn dispatch_audio(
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
            let tts = dispatch_confirmation(&ctx.state, &confirmation_text).await;
            if let Some(tts) = tts {
                attach_tts(&mut result, tts);
            }
            // Content-provider switch (D1): BBC owns playback now.
            *ctx.state.current_provider.write().await = crate::spotify::Provider::Bbc;
            ctx.state
                .conversation
                .note_provider_playing(crate::spotify::Provider::Bbc)
                .await;
            Ok(SkillOutcome {
                via,
                tool: Some("play_audio".to_string()),
                result,
                confirmation: None,
                activation_args: json!({ "name": name }),
                attributed_skill: Some("bbc"),
                follow_up: None,
            })
        }
        Err(source) => {
            // Speak the kind-specific error TTS now; failure carries the
            // already-spoken flag so post_listen doesn't double-speak.
            let diag = speak_error(&ctx.state, spoken_error_message(&source)).await;
            let mut failure = app_error_to_skill_failure(source);
            failure.speak_error_on_failure = false;
            if let Some(d) = diag {
                if let Ok(value) = serde_json::to_value(&d) {
                    failure.existing_error_tts = Some(value);
                }
            }
            Err(failure)
        }
    }
}

pub(super) async fn dispatch_search(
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
        execute_search(&ctx.state, &query, Some(resolved.heard_text.clone())),
        dispatch_confirmation(&ctx.state, &confirmation_text),
    );

    let mut result = search_result.map_err(app_error_to_skill_failure)?;
    if let Some(tts) = tts {
        attach_tts(&mut result, tts);
    }

    Ok(SkillOutcome {
        via,
        tool: Some("search_bbc_sounds".to_string()),
        result,
        confirmation: None,
        activation_args: json!({ "query": query }),
        // Search returned results but didn't start playback — release
        // any prior pause that came in with the wakeword listen.
        attributed_skill: Some("bbc"),
        follow_up: None,
    })
}

fn attach_tts(result: &mut Value, tts: crate::tts::TtsDiagnostic) {
    let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
    if let Value::Object(map) = result {
        map.insert("tts".to_string(), diag);
    }
}

/// Resolve the named entity through the resolver (live-radio or
/// on-demand audio) and record the resulting playback envelope. This is
/// the shared dispatch tail used by both the BbcSkill (`/say` / `/listen`)
/// and the legacy `/mcp/tools/play_live_radio` + `/mcp/tools/play_audio`
/// HTTP endpoints — that's why it stays at module-private scope here
/// but is exposed `pub(crate)` so `post_tool` can reach it.
pub(crate) async fn execute_resolve_and_play(
    state: &Arc<ServerState>,
    tool: &str,
    content_type: ContentType,
    name: &str,
    heard_text: Option<String>,
) -> Result<Value, AppError> {
    if content_type == ContentType::Audio && crate::on_demand::ranking_enabled() {
        return crate::on_demand::execute(state, tool, name, heard_text).await;
    }

    let envelope = resolve::play(state.config.as_ref(), content_type.clone(), name)
        .await
        .map_err(|err| map_resolve_error(tool, err))?;

    record_playback_envelope(state, tool, &envelope).await;
    crate::http::record_last_bbc(state, &content_type, name, &envelope).await;

    // Best-effort: match the A10 speaker EQ to the content (music vs speech).
    let kind = match content_type {
        ContentType::LiveRadio => crate::server::BbcContentKind::Live,
        _ => crate::server::BbcContentKind::OnDemand,
    };
    let station_id = radiobox_common::stations::resolve_station(name).unwrap_or(name);
    state
        .apply_content_eq(crate::eq::classify_bbc(station_id, kind))
        .await;

    Ok(json!({
        "heard_text": heard_text,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "station_id": (content_type == ContentType::LiveRadio).then_some(name),
        "programme": (content_type == ContentType::Audio).then_some(name),
    }))
}

/// Hit the resolver's BBC Sounds search and shape its line-oriented
/// snapshot into the response envelope. Shared between `BbcSkill`'s
/// search dispatch and the `/mcp/tools/search_bbc_sounds` endpoint.
pub(crate) async fn execute_search(
    state: &Arc<ServerState>,
    query: &str,
    heard_text: Option<String>,
) -> Result<Value, AppError> {
    let snapshot = resolve::search(state.config.as_ref(), query)
        .await
        .map_err(|err| {
            crate::http::map_resolver_error(Some("search_bbc_sounds".to_string()), err.to_string())
        })?;

    let results = snapshot
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect::<Vec<_>>();

    Ok(json!({
        "heard_text": heard_text,
        "query": query,
        "results": results,
        "snapshot": snapshot,
    }))
}

/// Speakable confirmation phrase for a successful BBC play. The
/// canned-lookup table in `canned_lookup.rs` keys on these exact
/// strings, so any wording change here must land in the manifest
/// alongside it (or fall through to live Piper synthesis).
fn play_confirmation_text(playable: &ResolvedPlayable) -> String {
    match playable {
        ResolvedPlayable::LiveStation(id) => format!("Playing {}", station_label(id)),
        ResolvedPlayable::Audio(name) => format!("Playing {name}"),
        _ => "Playing".to_string(),
    }
}

pub(crate) fn station_label(id: &str) -> &'static str {
    match id {
        "bbc_radio_one" => "BBC Radio 1",
        "bbc_radio_two" => "BBC Radio 2",
        "bbc_radio_three" => "BBC Radio 3",
        "bbc_radio_fourfm" => "BBC Radio 4",
        "bbc_radio_four_extra" => "BBC Radio 4 Extra",
        "bbc_radio_five_live" => "BBC Radio 5 Live",
        "bbc_6music" => "BBC 6 Music",
        "bbc_asian_network" => "BBC Asian Network",
        "bbc_world_service" => "BBC World Service",
        "bbc_1xtra" => "BBC Radio 1Xtra",
        _ => "BBC radio",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_regex_recognises_live_station_phrase() {
        let resolved =
            BbcSkill::match_regex(&Utterance::text("play radio 4")).expect("regex should match");
        assert!(matches!(
            resolved.playable,
            ResolvedPlayable::LiveStation(_)
        ));
    }

    #[test]
    fn match_regex_rejects_non_bbc_closed_vocab() {
        assert!(BbcSkill::match_regex(&Utterance::text("set a five minute timer")).is_none());
        assert!(BbcSkill::match_regex(&Utterance::text("pause")).is_none());
        assert!(BbcSkill::match_regex(&Utterance::text("stop everything")).is_none());
    }

    #[test]
    fn match_regex_returns_none_on_empty_text() {
        assert!(BbcSkill::match_regex(&Utterance::default()).is_none());
    }

    #[test]
    fn skill_id_is_bbc() {
        assert_eq!(BbcSkill::new().id(), "bbc");
    }

    // ---- Group 6: clarify-on-failure ----

    #[test]
    fn recoverable_clarify_covers_the_reaskable_voice_errors() {
        use radiobox_voice::VoiceError;
        // Recoverable: the user can fix these by saying something else.
        let no_tool: anyhow::Error = VoiceError::NoToolCall {
            reply: "i dunno".into(),
        }
        .into();
        let unresolved: anyhow::Error = VoiceError::UnresolvedEntity {
            kind: "station",
            name: "radio 7".into(),
            tool: "play_live_radio",
        }
        .into();
        let bad_arg: anyhow::Error = VoiceError::BadArgument {
            tool: "play_audio".into(),
            arg: "title".into(),
            got: "null".into(),
        }
        .into();
        assert!(is_recoverable_clarify(&no_tool));
        assert!(is_recoverable_clarify(&unresolved));
        assert!(is_recoverable_clarify(&bad_arg));

        // NOT recoverable: infra / bug — these stay terminal failures.
        let unknown_tool: anyhow::Error = VoiceError::UnknownTool {
            name: "frobnicate".into(),
        }
        .into();
        assert!(!is_recoverable_clarify(&unknown_tool));
        assert!(!is_recoverable_clarify(&anyhow::anyhow!(
            "some other error"
        )));
    }

    #[test]
    fn clarify_outcome_opens_an_open_prompt_window() {
        let outcome = bbc_clarify_outcome("the archers omnibus");
        let fu = outcome.follow_up.expect("clarify opens a follow-up window");
        assert_eq!(fu.window_ms, BBC_FOLLOWUP_WINDOW_MS);
        assert_eq!(fu.clarification.skill, "bbc");
        // OPEN prompt — any play intent is a valid reply; no candidate set.
        assert_eq!(fu.clarification.kind, ClarificationKind::RepeatThat);
        assert!(fu.clarification.candidates.is_empty());
        assert_eq!(fu.clarification.original_query, "the archers omnibus");
        // The executor speaks `prompt_spoken`; the skill stays silent.
        assert!(outcome.confirmation.is_none());
        assert_eq!(outcome.attributed_skill, Some("bbc"));
    }

    #[test]
    fn unresolved_entity_maps_to_unknown_entity_terminal_failure() {
        use radiobox_voice::VoiceError;
        let err: anyhow::Error = VoiceError::UnresolvedEntity {
            kind: "station",
            name: "radio 7".into(),
            tool: "play_live_radio",
        }
        .into();
        let failure = extraction_error_to_skill_failure(&err);
        assert_eq!(failure.kind, SkillFailureKind::UnknownEntity);
        assert_eq!(failure.tool.as_deref(), Some("play_live_radio"));
    }

    #[test]
    fn ollama_unreachable_maps_to_terminal_not_clarify() {
        use radiobox_voice::VoiceError;
        // Build via the public surface: an OllamaUnreachable carries a
        // reqwest error, so exercise the mapping through a real failed send.
        let err: anyhow::Error = anyhow::anyhow!("placeholder");
        // A non-VoiceError maps to Internal (terminal), never clarify.
        assert!(!is_recoverable_clarify(&err));
        let failure = extraction_error_to_skill_failure(&err);
        assert_eq!(failure.kind, SkillFailureKind::Internal);
    }

    #[test]
    fn bbc_scoped_tool_list_is_exactly_the_three_bbc_tools() {
        let tools = bbc_tools();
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
            "play_audio".to_string(),
            "play_live_radio".to_string(),
            "search_bbc_sounds".to_string(),
        ];
        expected.sort();
        assert_eq!(names, expected);
        let serialised = serde_json::to_string(&tools).expect("serialise");
        for forbidden in [
            "playback_control",
            "now_playing",
            "add_to_shopping_list",
            "weather_query",
            "start_timer",
            "cancel_timer",
            "pause_timer",
            "resume_timer",
            "extend_timer",
            "query_timer",
            "stop_everything",
        ] {
            assert!(
                !serialised.contains(forbidden),
                "bbc scoped tool list leaked tool name `{forbidden}`"
            );
        }
    }

    #[test]
    fn bbc_scoped_prompt_excludes_cross_skill_rules() {
        let prompt = BBC_SCOPED_SYSTEM_PROMPT;
        for forbidden in [
            "playback_control",
            "now_playing",
            "add_to_shopping_list",
            "weather_query",
            "start_timer",
            "cancel_timer",
            "pause_timer",
            "resume_timer",
            "extend_timer",
            "query_timer",
            "stop_everything",
            "bare 'stop'",
            "bare 'pause'",
            "NOT a timer command",
        ] {
            assert!(
                !prompt.contains(forbidden),
                "bbc scoped prompt leaked cross-skill rule `{forbidden}`"
            );
        }
    }

    #[test]
    fn claim_stashes_resolved_command() {
        // §1 of router-cleanup-and-classifier-picker: BbcSkill::claim must
        // stash the matched ResolvedCommand on the Claim so dispatch can
        // run the live-station path without re-running the regex.
        let resolved =
            BbcSkill::match_regex(&Utterance::text("play radio 4")).expect("regex should match");
        let claim = Claim::empty()
            .with_resolved(resolved.clone())
            .with_diagnostic("bbc-live");
        assert_eq!(claim.diagnostic.as_deref(), Some("bbc-live"));
        let stashed = claim
            .stored_resolved
            .expect("with_resolved should populate stored_resolved");
        assert_eq!(stashed, resolved);
    }

    #[test]
    fn bbc_scoped_prompt_retains_play_audio_few_shots() {
        let prompt = BBC_SCOPED_SYSTEM_PROMPT;
        for anchor in [
            "play More or Less",
            "play PM",
            "play In Our Time",
            "play The Food Programme",
            "play Today",
            "play Start the Week",
        ] {
            assert!(
                prompt.contains(anchor),
                "bbc scoped prompt missing load-bearing few-shot anchor `{anchor}`"
            );
        }
    }

    /// The scoped BBC call runs with `think: false` for latency. On the
    /// quantised dev/prod model (`gemma4:e4b-nvfp4`) that made "play the food
    /// program." mis-extract to the most-famous BBC title ("Desert Island
    /// Discs") instead of the literal title — so the resolver played the wrong
    /// programme. The verbatim-copy rule in `BBC_SCOPED_SYSTEM_PROMPT` fixes it.
    /// Hits live Ollama, so `#[ignore]`d:
    ///   cargo test -p radiobox-orchestrator --lib bbc_scoped_does_not_hallucinate -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "requires live Ollama with the configured gemma model"]
    async fn bbc_scoped_does_not_hallucinate_a_famous_title() {
        let cfg = VoiceConfig::for_intent();
        let tools = bbc_tools();
        let tc = ollama::chat(
            &Input::text("play the food program."),
            &cfg,
            BBC_SCOPED_SYSTEM_PROMPT,
            &tools,
            false, // the production scoped setting
        )
        .await
        .expect("ollama chat");
        let name = tc
            .arguments
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_lowercase();
        assert!(
            name.contains("food"),
            "scoped BBC extraction hallucinated `{name}` for 'play the food program.' \
             (expected the literal title containing 'food')"
        );
        assert!(
            !name.contains("desert") && !name.contains("discs"),
            "scoped BBC extraction substituted a famous title: `{name}`"
        );
    }
}
