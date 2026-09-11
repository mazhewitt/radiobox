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

/// Fixed target for "the news" in the closed generic-BBC vocabulary: the BBC
/// News *brand*, whose children are the rolling five-minute World Service
/// bulletins.
///
/// The brand, not one of its episodes: bulletin PIDs change every hour
/// (`w1730nkr332chyv` at 11:01 GMT, `w1730nkr332cmpz` at 12:01), so a baked-in
/// episode is stale before the next turn. The brand is the only stable
/// address, and the resolver turns it into today's bulletin at play time.
///
/// **This was `p02nq0gn` (the Global News Podcast) until 2026-08-02, and the
/// reason it wasn't the brand is worth keeping.** When this vocabulary
/// shipped, a brand PID genuinely was not playable: `/sounds/play/p002vsmz` is
/// 404, the tier3 browser path could not extract a VPID from a brand page, and
/// "play the news" failed the turn outright on the dev VM
/// (`provider-routing-index-probe` task 2.7). That is no longer true —
/// `resolver/src/resolver/brandEpisode.ts` resolves a brand to its playable
/// child through the Programmes JSON API (`episodes/last.json` →
/// `children.json` → `playlist.json`), and the raw-PID passthrough in
/// `mergedSearch.ts` already emits `/sounds/brand/<pid>` for a PID that isn't
/// in the podcast directory, which is exactly the route that reaches it.
/// Verified live 2026-08-02 by calling `resolveBrandEpisodeVpid('p002vsmz')`
/// itself against the real Programmes API — not by hand-fetching the endpoints,
/// which bypasses the checks the resolver applies:
/// `{vpid: "p0p128cm", episodePid: "w1730nkr332cmpz", title: "BBC News — …"}`.
///
/// That distinction matters here. Every child of this brand reports
/// `is_available_mediaset_pc_sd: false` with a null `available_until`, and
/// `brandEpisode.ts` *does* reject on exactly that (`if
/// (child.is_available_mediaset_pc_sd !== true) return null`) — but only on the
/// `children.json` fallback path. The `last.json` path this brand takes goes
/// straight to `playlist.json`, which is the authoritative playability answer
/// and returns two versions. `archive/07-sounds-exclusives-catalog` warned that
/// this flag would make the news target "miss"; for the `last.json` path it does
/// not. Do not re-derive that from the flag alone — run the function.
///
/// The trade accepted with that change: the Global News Podcast is a ~30-minute
/// programme on the fast tier1 RSS path; this is a ~6-minute bulletin on the
/// tier3 brand path, costing two to three JSON round-trips (measured 240–459 ms
/// each from inside the resolver's netns). Slower, and much closer to what
/// someone asking for "the news" means.
const NEWS_PROGRAMME_PID: &str = "p002vsmz";

/// Closed, fully-anchored generic-BBC vocabulary: "the radio" and "the
/// news" only. Checked AFTER `STATION_PATTERNS` so specific station names
/// ("radio 4") keep winning — these alternations only match the bare
/// words "radio" / "news" with no qualifier. Anchoring end-to-end (`^...$`)
/// is load-bearing: "play the news quiz" / "play the news agents" must NOT
/// match, or the generic claim would hijack every "The News …" title.
const GENERIC_PHRASE_INNER: &str = r"(?P<g>radio|news)";

static GENERIC_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    let g = GENERIC_PHRASE_INNER;
    vec![
        // "Play the radio", "Play the news"
        Regex::new(&format!(r"^play (?:the )?{g}$")).unwrap(),
        // "Put on the radio", "Stick the news on", "Can you turn on the radio please"
        Regex::new(&format!(
            r"^(?:can you )?(?:put|stick|turn) (?:on )?(?:the )?{g}(?: on)?(?: please)?$"
        ))
        .unwrap(),
        // "I want to listen to the news"
        Regex::new(&format!(
            r"^i (?:want to|wanna|would like to) listen to (?:the )?{g}$"
        ))
        .unwrap(),
        // Bare: "The radio", "The news"
        Regex::new(&format!(r"^the {g}$")).unwrap(),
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
        // Closed generic-BBC vocabulary, checked after the (more specific)
        // station patterns so "play radio 4" keeps resolving to the named
        // station rather than falling into the generic "radio" branch.
        for re in GENERIC_PATTERNS.iter() {
            if let Some(caps) = re.captures(&normalised) {
                let generic = caps.name("g")?.as_str();
                let playable = match generic {
                    "radio" => ResolvedPlayable::LiveStation("bbc_radio_fourfm".to_string()),
                    "news" => ResolvedPlayable::Audio(NEWS_PROGRAMME_PID.to_string()),
                    _ => return None,
                };
                return Some(ResolvedCommand {
                    playable,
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

    /// Deterministic, LLM-free check: does `text` match `match_regex`'s
    /// full closed vocabulary — either a live-station phrase ("radio 4",
    /// "BBC Radio 4.", "6 Music", …) OR the generic-BBC vocabulary ("the
    /// radio", "the news")? Despite the name (kept as-is: this is also
    /// called from `follow_up.rs`, and renaming would widen an unrelated
    /// diff), a `true` result does NOT always mean the utterance resolves
    /// to a live station — "the news" matches here too, and resolves to
    /// `ResolvedPlayable::Audio(NEWS_PROGRAMME_PID)`, not a station. Callers that
    /// care only need "is this in the closed vocabulary", which is what
    /// this checks; the resolved kind, if needed, comes from `match_regex`
    /// directly. `normalise_utterance` (called inside `match_regex`)
    /// lowercases and strips punctuation, so this is immune to ASR
    /// casing/punctuation shape differences between models (e.g. small.en
    /// vs medium.en transcribing the same reply differently) — see
    /// `crate::follow_up::resolve_decision`, which uses this to make the
    /// no-wake follow-up window's canonical-vocabulary-reply path
    /// model-shape-immune instead of relying on the LLM decider to be
    /// robust to casing.
    pub(crate) fn claims_live_station(text: &str) -> bool {
        Self::match_regex(&Utterance::text(text.to_string())).is_some()
    }
}

static BBC_KEYWORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bbbc\b").expect("compile bbc keyword regex"));

/// Leading-verb patterns for the index-probe gate (task 3.2 of
/// `provider-routing-index-probe`). Mirrors the verb vocabulary in
/// `STATION_PATTERNS`/`GENERIC_PATTERNS` (`play`, `put on`, `stick on`,
/// `listen to`) but — unlike those closed-vocab patterns — accepts ANY
/// non-empty subject, because this gate only decides whether to issue a
/// network probe, not whether to claim the turn outright. Deliberately
/// narrower phrasing than `STATION_PATTERNS` (no "can you", "i want to",
/// trailing "on"/"please"): a turn that wrongly skips the probe just gets
/// today's behaviour, while a turn that wrongly probes costs a needless
/// network hop on the voice path, so the gate stays conservative.
static PLAY_COMMAND_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"^play (?P<subj>.+)$").unwrap(),
        Regex::new(r"^put on (?P<subj>.+)$").unwrap(),
        Regex::new(r"^stick on (?P<subj>.+)$").unwrap(),
        Regex::new(r"^listen to (?P<subj>.+)$").unwrap(),
    ]
});

/// Does `text` look like a play command, and if so, what's the subject?
/// Runs on the same `normalise_utterance` pass as `match_regex` so casing
/// / punctuation / wake-word / filler stripping stays in parity with the
/// rest of the BBC closed vocabulary. Returns `None` for an utterance that
/// doesn't start with one of the leading verbs at all, or whose subject is
/// empty/whitespace-only (the resolver 400s on a blank `q`, which would be
/// a wasted round trip on the probe path).
pub(crate) fn extract_play_subject(text: &str) -> Option<String> {
    let normalised = normalise_utterance(text);
    for re in PLAY_COMMAND_PATTERNS.iter() {
        if let Some(caps) = re.captures(&normalised) {
            let subject = caps.name("subj")?.as_str().trim();
            return if subject.is_empty() {
                None
            } else {
                Some(subject.to_string())
            };
        }
    }
    None
}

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
        // Class-3 re-entry carrying one of THIS skill's episode candidates
        // ("yes" to the unheard-episode offer, or the "no" fallback). The
        // spoken label cannot be re-resolved into an episode pid, so the pid
        // travels as the candidate id and is read back here — before any
        // regex/LLM extraction, which would only re-resolve the programme and
        // play the latest again.
        if let Some((programme_id, episode_pid)) = ctx
            .follow_up_candidate_id
            .as_deref()
            .and_then(crate::skills::episode_play::parse_episode_candidate_id)
        {
            return dispatch_episode_answer(
                ctx,
                &programme_id,
                &episode_pid,
                &utt.text,
                IntentVia::Regex,
            )
            .await;
        }
        if let Some(resolved) = claim.stored_resolved.take() {
            // Station patterns resolve to `LiveStation`; the generic-BBC
            // vocabulary's "the news" resolves to `Audio(p002vsmz)` — route
            // by the resolved playable kind rather than assuming live-station
            // unconditionally.
            return match &resolved.playable {
                ResolvedPlayable::Audio(_) => {
                    dispatch_audio(ctx, &resolved, IntentVia::Regex).await
                }
                _ => dispatch_live_station(ctx, &resolved, IntentVia::Regex).await,
            };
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

/// How long the on-demand "did you mean" window stays open.
///
/// Longer than the clarify-on-failure window because the prompt itself is
/// longer: this one reads up to `MAX_OFFERED` (3) programme titles aloud before
/// the user may answer, and the deadline covers the speaking as well as the
/// thinking.
const BBC_PICK_FROM_WINDOW_MS: u64 = 15_000;

/// Build the "did you mean" outcome: the first production **closed**,
/// candidate-backed clarification in the system.
///
/// Wording, per task 4.4 — this is a question ASKED ALOUD and answered by voice,
/// so it is short, it names the options rather than numbering them (a spoken
/// "option two" is a worse handle than the title itself, and the follow-up
/// decider matches replies against the labels), and the options are
/// distinguishable by ear because [`crate::on_demand::offered_shortlist`]
/// deduped them on their spoken form.
///
/// `confirmation: None` — the documented mutual exclusion. The `/listen`
/// executor speaks `prompt_spoken` as the turn's utterance and IGNORES
/// `confirmation`; it also `debug_assert!`s that the two are not both set.
///
/// Interaction budget: one confirm per turn. The bound is enforced by
/// `ctx.is_follow_up` at the call site (a turn that ARRIVED through a window
/// never opens another), not by `rounds_used` — nothing reads `rounds_used` as a
/// cap today; it is a span attribute. A "no" needs no handling here: the
/// follow-up pre-check classifies bare dismissals ("no", "nope", "not that",
/// "never mind") before the decider is consulted, closing the window with
/// nothing played. Silence does the same on the deadline (D2).
fn bbc_pick_from_outcome(via: IntentVia, ask: &crate::on_demand::AskUser) -> SkillOutcome {
    let labels: Vec<&str> = ask.offered.iter().map(|c| c.title.as_str()).collect();
    let clarification = Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::PickFrom,
        candidates: ask
            .offered
            .iter()
            .map(|c| radiobox_voice::skill::Candidate {
                id: c.programme_id.clone(),
                label: c.title.clone(),
            })
            .collect(),
        original_query: ask.query.clone(),
        prompt_spoken: pick_from_prompt(&labels),
        rounds_used: 0,
        on_dismiss: None,
    };
    SkillOutcome {
        via,
        tool: None,
        result: json!({
            "clarify": true,
            "kind": "pick_from",
            "programme": ask.query,
            "candidates": ask
                .offered
                .iter()
                .map(|c| json!({ "id": c.programme_id, "label": c.title }))
                .collect::<Vec<_>>(),
        }),
        confirmation: None,
        activation_args: json!({ "name": ask.query }),
        attributed_skill: Some("bbc"),
        follow_up: Some(FollowUp {
            window_ms: BBC_PICK_FROM_WINDOW_MS,
            clarification,
        }),
    }
}

/// How long the unheard-episode window stays open. Shorter than the "did you
/// mean" window: the prompt names no titles, and the answer is yes or no.
const BBC_EPISODE_OFFER_WINDOW_MS: u64 = 12_000;

/// The unheard-episode offer (`episode-navigation`): a `PickFrom` window with
/// exactly one candidate — the newest unheard episode of the latest episode's
/// edition — and a dismissal fallback that plays the latest anyway.
///
/// Why `PickFrom` with one candidate rather than a new yes/no kind: the answer
/// space genuinely IS one candidate ("find one you haven't listened to" has
/// exactly one referent), and the shipped confirm-the-guess window is the same
/// shape. What is new is not the kind but the DISMISSAL outcome, which is why
/// the change landed as `on_dismiss` (design decision 6).
///
/// The candidate `id` is a machine handle
/// (`episode-<programme_id>-<episode_pid>`) because the spoken label cannot
/// name an episode pid; the `label` is the confirmation body the re-entry turn
/// speaks, which is why it carries the programme as well as the episode title.
fn bbc_episode_offer_outcome(via: IntentVia, ask: &crate::on_demand::EpisodeAsk) -> SkillOutcome {
    let candidate = radiobox_voice::skill::Candidate {
        id: ask.candidate_id(),
        label: ask.candidate_label(),
    };
    let latest = radiobox_voice::skill::Candidate {
        id: ask.latest_id(),
        label: ask.latest_label(),
    };
    let clarification = Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::PickFrom,
        candidates: vec![candidate.clone()],
        original_query: ask.query.clone(),
        prompt_spoken: crate::skills::episode_play::UNHEARD_OFFER_PROMPT.to_string(),
        rounds_used: 0,
        // "No" plays the latest anyway (spec: "No plays the latest anyway").
        on_dismiss: Some(radiobox_voice::skill::DismissFallback::RunCandidate {
            candidate: latest,
        }),
    };
    SkillOutcome {
        via,
        tool: None,
        result: json!({
            "clarify": true,
            "kind": "pick_from",
            "programme": ask.query,
            "episode_offer": true,
            "candidates": [{ "id": candidate.id, "label": candidate.label }],
        }),
        confirmation: None,
        activation_args: json!({ "name": ask.query }),
        attributed_skill: Some("bbc"),
        follow_up: Some(FollowUp {
            window_ms: BBC_EPISODE_OFFER_WINDOW_MS,
            clarification,
        }),
    }
}

/// Play a specific episode, chosen by a reply to the unheard-episode window.
///
/// Reached on BOTH answers: "yes" (the offered unheard episode) and "no" (the
/// dismissal fallback's latest episode) re-enter through the same
/// `FollowUpAction::RunAnswer` path, differing only in which candidate rides
/// along. `spoken_label` is the candidate's label — the confirmation body —
/// and the resume suffix is added here from the listing's memory flags.
async fn dispatch_episode_answer(
    ctx: &OrchestratorContext,
    programme_id: &str,
    episode_pid: &str,
    spoken_label: &str,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let cfg = ctx.state.config.as_ref();

    // Best-effort: the listing supplies this episode's own resume point. A
    // failure costs the seek and the suffix, never the play.
    let mut resume_from_s = match resolve::programme_episodes(cfg, programme_id, None).await {
        Ok(listing) => listing
            .episodes
            .iter()
            .find(|e| e.episode_pid == episode_pid)
            .and_then(|e| e.resume_from_s)
            .filter(|s| *s >= 120.0)
            .map(|s| s as u32),
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id,
                "episode listing unavailable on the answer turn"
            );
            None
        }
    };

    let candidate = crate::ranking::Candidate {
        programme_id: programme_id.to_string(),
        title: spoken_label.to_string(),
        // The resolver's chosen-candidate schema requires a non-empty href
        // (`minLength: 1`); found on the first VM run — an empty string was a
        // 400 on every "yes". The brand href is what the cold-resume path sends.
        href: format!("/sounds/brand/{programme_id}"),
        source: Some("tier1".to_string()),
        score: None,
        phonetic: false,
    };

    let envelope = resolve::play_chosen(cfg, &candidate, Some(episode_pid))
        .await
        .map_err(|err| app_error_to_skill_failure(map_resolve_error("play_audio", err)))?;

    if let Some(position_s) = resume_from_s {
        if envelope.state == "playing" {
            if let Err(err) = resolve::seek(cfg, position_s, resolve::SeekMode::Absolute).await {
                tracing::warn!(
                    ?err,
                    position_s,
                    episode.seek_failed = true,
                    "episode resume seek failed; playing from the start"
                );
                // Playing from the start: neither the confirmation nor the
                // envelope may claim a position we did not reach.
                resume_from_s = None;
            }
        }
    }

    let mut result = json!({
        "heard_text": spoken_label,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "programme": spoken_label,
        "chosen_programme_id": programme_id,
        "episode_pid": episode_pid,
    });
    if let Some(position_s) = resume_from_s {
        result["resume_from_s"] = json!(position_s);
    }

    record_playback_envelope(&ctx.state, "play_audio", &envelope).await;
    crate::http::record_last_bbc(&ctx.state, &ContentType::Audio, spoken_label, &envelope).await;
    ctx.state
        .apply_content_eq(crate::eq::classify_bbc(
            spoken_label,
            crate::server::BbcContentKind::OnDemand,
        ))
        .await;

    let confirmation_text =
        crate::skills::episode_play::episode_confirmation(spoken_label, None, resume_from_s, None);
    // Recorded on the envelope as well as spoken: the HTTP surface (and the
    // tests) can then see the exact string that went to TTS.
    result["spoken_confirmation"] = json!(confirmation_text);
    if let Some(tts) = dispatch_confirmation(&ctx.state, &confirmation_text).await {
        attach_tts(&mut result, tts);
    }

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
        activation_args: json!({ "name": spoken_label }),
        attributed_skill: Some("bbc"),
        follow_up: None,
    })
}

/// Whether this turn may answer an ambiguous resolution with a QUESTION, rather
/// than having to degrade to a refusal. Two independent reasons it may not:
///
/// 1. **The channel has no window.** `/say` and WhatsApp both discard
///    `SkillOutcome::follow_up` — see [`Channel::can_open_follow_up_window`].
///    Returning a window there would be silently unhonoured, and on WhatsApp it
///    would additionally be reported to the user as a ▶️ success.
/// 2. **This turn ARRIVED through a window.** One confirm per turn: a second
///    question is a loop. The bound is `ctx.is_follow_up` — NOT `rounds_used`,
///    which is set to 0 by every constructor and only ever read as a span
///    attribute. The loop is reachable without this check: an answered
///    programmes-index title never short-circuits, so the re-entry can return a
///    phonetic candidate and ask again.
///
/// Both degrade to `unknown_entity`, never to a play. That is the same instinct
/// as [`crate::on_demand::PlayOutcome::played_or_refuse`] on the MCP surface,
/// and unlike the interim refusal issue 03 originally proposed it is confined to
/// turns that cannot ask, rather than applied to the ones that can.
fn may_open_window(ctx: &OrchestratorContext) -> bool {
    ctx.channel.can_open_follow_up_window() && !ctx.is_follow_up
}

/// The spoken "did you mean" question. Read aloud, so: no ids, no numbering, no
/// punctuation that does not survive TTS, and a natural "A, B, or C" list.
///
/// Known and accepted: a title that itself contains a comma or the word "or"
/// makes the spoken list ambiguous by ear ("Did you mean More or Less or Less
/// Ordinary?" already reads a little oddly). Real BBC titles rarely do, the
/// decider matches the reply against the labels rather than parsing the prompt,
/// and any fix is a TTS-phrasing question rather than a correctness one.
fn pick_from_prompt(labels: &[&str]) -> String {
    let list = match labels {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} or {b}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    };
    format!("I'm not sure. Did you mean {list}?")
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
        on_dismiss: None,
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
            false,
        ),
        dispatch_confirmation(&ctx.state, &confirmation_text),
    );

    // Live radio never reaches the ranked on-demand path (that arm is gated on
    // `ContentType::Audio`), so this is always `Played`. `played_or_refuse`
    // states that as a refusal rather than a `panic!` or an `unwrap`: if the
    // gating ever changes, a station turn degrades to "not found" instead of
    // blind-playing whatever the shortlist's first entry happened to be.
    let mut result = match play_result.and_then(|p| p.played_or_refuse("play_live_radio", &id)) {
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
    // Whether this turn is in a position to ask at all is decided BEFORE the
    // resolution runs: a channel with no window (or a turn that already asked)
    // must not have the heard-aware branch hold back a play it can never
    // follow up on — it plays the latest, as before this capability.
    let can_ask = may_open_window(ctx);
    let play_result = execute_resolve_and_play(
        &ctx.state,
        "play_audio",
        ContentType::Audio,
        &name,
        Some(resolved.heard_text.clone()),
        can_ask,
    )
    .await;

    // Three outcomes, all visible here — this is the wire group 4 exists to add.
    match play_result {
        // 1. It played. Today's path, byte-identical, and the ONLY arm that can
        //    reach a `deterministic_clear` or catalog-short-circuit turn: those
        //    never produce an `Ask`, so the ~1 s fast path opens no window and
        //    pays nothing for this change (task 4.5).
        Ok(crate::on_demand::PlayOutcome::Played(mut result)) => {
            // The heard-aware branch may have rephrased the confirmation
            // ("…, <episode title>, from 14 minutes in"). Absent ⇒ today's
            // wording, byte-identical, canned-WAV hit intact.
            let confirmation_text = result
                .get("spoken_confirmation")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| play_confirmation_text(&resolved.playable));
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
        // 2. It asked. Nothing played, nothing was recorded as playing, and the
        //    turn returns a no-wake window over the shortlist instead — when
        //    this turn is in a position to ask at all. See [`may_open_window`]
        //    for the two cases that are not, both of which degrade to a refusal
        //    rather than to the blind play this change removes.
        Ok(crate::on_demand::PlayOutcome::Ask(ask)) => {
            if !may_open_window(ctx) {
                tracing::info!(
                    channel = ?ctx.channel,
                    is_follow_up = ctx.is_follow_up,
                    query = %name,
                    offered = ask.offered.len(),
                    "on-demand ambiguous: refused rather than asked (this turn cannot ask)"
                );
                return Err(app_error_to_skill_failure(AppError::UnknownEntity {
                    tool: "play_audio".to_string(),
                    message: format!("Ambiguous on-demand query and this turn cannot ask: {name}"),
                }));
            }
            Ok(bbc_pick_from_outcome(via, &ask))
        }
        // 2b. The programme resolved, but its latest episode has been heard:
        //     offer the newest unheard one. `can_ask` was consulted before the
        //     resolution ran, so reaching here means the window is openable.
        Ok(crate::on_demand::PlayOutcome::AskEpisode(ask)) => {
            Ok(bbc_episode_offer_outcome(via, &ask))
        }
        // 3. It failed.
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
    can_ask: bool,
) -> Result<crate::on_demand::PlayOutcome, AppError> {
    if content_type == ContentType::Audio && crate::on_demand::ranking_enabled() {
        return crate::on_demand::execute(state, tool, name, heard_text, can_ask).await;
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

    // The unranked path has no notion of ambiguity: it asks the resolver to play
    // a named thing and it either plays or errors. `Played` by construction.
    Ok(crate::on_demand::PlayOutcome::Played(json!({
        "heard_text": heard_text,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "station_id": (content_type == ContentType::LiveRadio).then_some(name),
        "programme": (content_type == ContentType::Audio).then_some(name),
    })))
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
        ResolvedPlayable::Audio(name) => format!("Playing {}", audio_label(name)),
        _ => "Playing".to_string(),
    }
}

/// Human label for an `Audio` payload. Normally the payload IS the heard name
/// ("In Our Time") and speaks fine as-is — but the closed generic-BBC
/// vocabulary resolves to a known programme PID, and `p002vsmz` read aloud is not
/// an acceptable confirmation. Mirrors [`station_label`]: a closed lookup for
/// the ids we mint ourselves, pass-through for everything else.
///
/// This lookup is load-bearing for the brand target specifically: the resolver
/// names the resolved bulletin from its `display_titles`, giving
/// `"BBC News — 02/08/2026 12:01 GMT"`. Reading a timestamp aloud would be a
/// worse confirmation than the one it replaced, so the label is minted here
/// from the PID we sent rather than taken from what came back.
pub(crate) fn audio_label(name: &str) -> &str {
    match name {
        NEWS_PROGRAMME_PID => "BBC News",
        other => other,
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
#[path = "bbc_tests.rs"]
mod tests;
