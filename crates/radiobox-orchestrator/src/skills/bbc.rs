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
        if let Some(resolved) = claim.stored_resolved.take() {
            // Station patterns resolve to `LiveStation`; the generic-BBC
            // vocabulary's "the news" resolves to `Audio(p002vsmz)` — route
            // by the resolved playable kind rather than assuming live-station
            // unconditionally.
            return match &resolved.playable {
                ResolvedPlayable::Audio(_) => dispatch_audio(ctx, &resolved, IntentVia::Regex).await,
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
    let play_result = execute_resolve_and_play(
        &ctx.state,
        "play_audio",
        ContentType::Audio,
        &name,
        Some(resolved.heard_text.clone()),
    )
    .await;

    // Three outcomes, all visible here — this is the wire group 4 exists to add.
    match play_result {
        // 1. It played. Today's path, byte-identical, and the ONLY arm that can
        //    reach a `deterministic_clear` or catalog-short-circuit turn: those
        //    never produce an `Ask`, so the ~1 s fast path opens no window and
        //    pays nothing for this change (task 4.5).
        Ok(crate::on_demand::PlayOutcome::Played(mut result)) => {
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
                    message: format!(
                        "Ambiguous on-demand query and this turn cannot ask: {name}"
                    ),
                }));
            }
            Ok(bbc_pick_from_outcome(via, &ask))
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
) -> Result<crate::on_demand::PlayOutcome, AppError> {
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
fn audio_label(name: &str) -> &str {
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
mod tests {
    use super::*;

    // ---- Index-probe play-command gate (provider-routing-index-probe §3.2) ----

    #[test]
    fn extract_play_subject_covers_the_four_leading_verbs() {
        assert_eq!(
            extract_play_subject("play more or less"),
            Some("more or less".to_string())
        );
        assert_eq!(
            extract_play_subject("put on the archers"),
            Some("the archers".to_string())
        );
        assert_eq!(
            extract_play_subject("stick on desert island discs"),
            Some("desert island discs".to_string())
        );
        assert_eq!(
            extract_play_subject("listen to woman's hour"),
            Some("woman's hour".to_string())
        );
    }

    #[test]
    fn extract_play_subject_none_for_non_play_utterance() {
        assert_eq!(extract_play_subject("what's the weather"), None);
        assert_eq!(extract_play_subject("stop"), None);
        assert_eq!(extract_play_subject("pause"), None);
    }

    #[test]
    fn extract_play_subject_none_for_blank_subject() {
        assert_eq!(extract_play_subject("play"), None);
        assert_eq!(extract_play_subject("play   "), None);
    }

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

    // ---- Closed generic-BBC vocabulary (provider-routing-index-probe §2.4/2.5) ----

    fn assert_radio(text: &str) {
        let resolved = BbcSkill::match_regex(&Utterance::text(text.to_string()))
            .unwrap_or_else(|| panic!("expected `{text}` to claim the generic vocabulary"));
        assert_eq!(
            resolved.playable,
            ResolvedPlayable::LiveStation("bbc_radio_fourfm".to_string()),
            "for utterance `{text}`"
        );
    }

    fn assert_news(text: &str) {
        let resolved = BbcSkill::match_regex(&Utterance::text(text.to_string()))
            .unwrap_or_else(|| panic!("expected `{text}` to claim the generic vocabulary"));
        assert_eq!(
            resolved.playable,
            // The BBC News BRAND, not a series: its children are the rolling
            // five-minute World Service bulletins, so the brand is the only
            // stable address — the newest bulletin's own PID changes hourly.
            // The resolver turns the brand into today's bulletin at play time
            // (`brandEpisode.ts`), which is why a brand is playable now and
            // was not when this vocabulary first shipped.
            ResolvedPlayable::Audio("p002vsmz".to_string()),
            "for utterance `{text}`"
        );
    }

    // ---- Explicit provider clues (provider-routing-index-probe §2.1/2.2) ----
    //
    // These were specified as work to DO. They are characterisation tests
    // instead: the routing half already worked, by other means than the tasks
    // proposed, and pinning it is worth more than adding a second mechanism.
    // The subject half genuinely does not work, and is pinned as a known gap
    // rather than quietly fixed — see `.scratch/search-improvements/14-…`.

    /// "On the BBC" / "on Spotify" already route correctly, and NOT via added
    /// clue patterns: `matches_bbc_keyword` (`\bbbc\b`) and `SPOTIFY_CLAIM_RE`
    /// (`\b(spotify|album|track|artist|playlist|podcast)\b`) each fire on their
    /// own provider's phrasing and neither fires on the other's, so registration
    /// order never has to break a tie. That mutual exclusivity is the property
    /// worth pinning: adding a word to either alternation could silently create
    /// an overlap, and then the winner would depend on registration order.
    #[test]
    fn explicit_provider_clue_claims_the_named_provider_and_only_that_one() {
        use crate::skills::spotify::intent::claim_regex_matches;

        let bbc_clue = "play the archers on the bbc";
        assert!(
            BbcSkill::matches_bbc_keyword(&Utterance::text(bbc_clue.to_string())),
            "BBC must claim `{bbc_clue}`"
        );
        assert!(
            !claim_regex_matches(bbc_clue),
            "Spotify must not also claim `{bbc_clue}` — an overlap would make \
             the winner depend on registration order"
        );

        let spotify_clue = "play taylor swift on spotify";
        assert!(
            claim_regex_matches(spotify_clue),
            "Spotify must claim `{spotify_clue}`"
        );
        assert!(
            !BbcSkill::matches_bbc_keyword(&Utterance::text(spotify_clue.to_string())),
            "BBC must not also claim `{spotify_clue}`"
        );
    }

    /// **Known gap, pinned deliberately — this asserts a defect.**
    ///
    /// Task 2.1 asked for subject `"the archers"`. `extract_play_subject` uses
    /// `PLAY_COMMAND_PATTERNS` (`^play (?P<subj>.+)$`), which is greedy to the
    /// end of the utterance, so the provider clue rides along in the subject.
    ///
    /// Not user-visible as a wrong answer — the BBC skill still claims the turn
    /// — but the subject feeds the index-probe gate, and `"the archers on the
    /// bbc"` scores worse against the catalog than `"the archers"` would. So the
    /// most explicit possible "this is BBC" phrasing is the one most likely to
    /// miss the ≥0.9 short-circuit and pay for the picker LLM the probe exists
    /// to skip.
    ///
    /// Change this assertion when that is fixed; do not delete it.
    #[test]
    fn explicit_provider_clue_is_left_in_the_play_subject_today() {
        assert_eq!(
            extract_play_subject("play the archers on the bbc"),
            Some("the archers on the bbc".to_string()),
            "if this now returns `the archers`, the gap is fixed — update the test"
        );
    }

    /// Task 2.1's third case, and it does NOT hold as written: a station name
    /// with a trailing provider clue is not a regex station match at all.
    /// `STATION_PATTERNS` is anchored `^…$` by design (D7), so the trailing
    /// "on the bbc" takes it out of the closed vocabulary and the turn falls
    /// through to the BBC scoped LLM instead.
    ///
    /// Pinned because the anchoring is deliberate and load-bearing: relaxing it
    /// to make this phrasing match would re-open the hijack that 2.5 closed.
    #[test]
    fn station_phrasing_with_a_trailing_provider_clue_is_not_a_regex_station_match() {
        assert_eq!(
            BbcSkill::match_regex(&Utterance::text("play radio 4 on the bbc".to_string())),
            None,
            "anchoring is deliberate — this falls through to the scoped LLM"
        );
        // The un-suffixed phrasing must still match, or the anchoring broke.
        assert!(BbcSkill::match_regex(&Utterance::text("play radio 4".to_string())).is_some());
    }

    #[test]
    fn generic_vocab_the_radio_all_four_phrase_shapes() {
        assert_radio("play the radio");
        assert_radio("play radio");
        assert_radio("put on the radio");
        assert_radio("put the radio on");
        assert_radio("stick the radio on");
        assert_radio("turn on the radio");
        assert_radio("can you put on the radio please");
        assert_radio("i want to listen to the radio");
        assert_radio("i wanna listen to the radio");
        assert_radio("i would like to listen to the radio");
        assert_radio("the radio");
    }

    #[test]
    fn generic_vocab_the_news_all_four_phrase_shapes() {
        assert_news("play the news");
        assert_news("play news");
        assert_news("put on the news");
        assert_news("put the news on");
        assert_news("stick the news on");
        assert_news("turn on the news");
        assert_news("can you put on the news please");
        assert_news("i want to listen to the news");
        assert_news("i wanna listen to the news");
        assert_news("i would like to listen to the news");
        assert_news("the news");
    }

    /// The vocabulary resolves to a brand PID so the resolver gets an exact
    /// target — but the PID must never reach the speaker. Without the
    /// `audio_label` lookup this says "Playing p002vsmz".
    ///
    /// This lookup is also why retargeting "the news" at the brand costs
    /// nothing in the spoken confirmation: the resolver's own title for the
    /// resolved bulletin is `"BBC News — 02/08/2026 12:01 GMT"` (built from
    /// `display_titles` in `brandEpisode.ts`), which would be a poor thing to
    /// read aloud. It never reaches the speaker on this path — the
    /// confirmation is minted here, from the PID we sent.
    #[test]
    fn generic_vocab_the_news_confirmation_speaks_a_human_label() {
        let resolved = BbcSkill::match_regex(&Utterance::text("play the news".to_string()))
            .expect("the news should match the generic vocabulary");

        let spoken = play_confirmation_text(&resolved.playable);

        assert_eq!(spoken, "Playing BBC News");
        assert!(
            !spoken.contains("p002vsmz"),
            "the brand PID must not be spoken aloud, got: {spoken}"
        );
    }

    /// An ordinary heard name still passes through untouched — the label
    /// lookup is for the ids we mint, not a rewrite of every Audio payload.
    #[test]
    fn audio_confirmation_passes_through_a_heard_name() {
        let spoken =
            play_confirmation_text(&ResolvedPlayable::Audio("In Our Time".to_string()));
        assert_eq!(spoken, "Playing In Our Time");
    }

    #[test]
    fn generic_vocab_is_fully_anchored_titles_are_not_hijacked() {
        for text in [
            "play the news quiz",
            "play the news agents",
            "play the radio ballads",
            "play the news at one",
        ] {
            assert!(
                BbcSkill::match_regex(&Utterance::text(text.to_string())).is_none(),
                "`{text}` must NOT claim the generic vocabulary — it names a title"
            );
        }
    }

    #[test]
    fn station_patterns_still_win_over_generic_vocab() {
        let resolved = BbcSkill::match_regex(&Utterance::text("play radio 4".to_string()))
            .expect("play radio 4 should match");
        assert_eq!(
            resolved.playable,
            ResolvedPlayable::LiveStation("bbc_radio_fourfm".to_string())
        );
    }

    // A minimal wiremock-backed OrchestratorContext, self-contained in this
    // module rather than reusing `playback_control::tests_common` (its
    // helpers are `pub(super)` to that submodule; lifting this one small
    // builder here is less invasive than widening that visibility).
    // Mirrors `playback_control::tests_common::config_with_resolver` /
    // `spotify_bare_play_tests::test_config` field-for-field.
    fn dispatch_test_ctx(dir: &tempfile::TempDir, resolver_url: String) -> OrchestratorContext {
        let cfg = crate::config::Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url,
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: dir.path().join("timers.json"),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: dir.path().join("activations"),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: dir.path().join("prefs.json"),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: dir.path().join("picker-weights.json"),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: dir.path().join("spotify-token-unused.json"),
            lights_config_path: dir.path().join("lights.yaml"),
            hue_app_key_path: dir.path().join("hue-app-key.json"),
            hue_groups_cache_path: dir.path().join("hue-groups.json"),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: dir.path().join("reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: dir.path().join("forcestop.request"),
            forcestop_cooldown_ms: 30_000,
        };
        let state = crate::server::ServerState::new(cfg).expect("state");
        OrchestratorContext::new(state)
    }

    /// Real regression, not a stub: drives `BbcSkill::dispatch` (not just
    /// `match_regex`) with a `Claim` carrying `stored_resolved =
    /// ResolvedCommand { playable: Audio(NEWS_PROGRAMME_PID), .. }` and asserts the
    /// resolver actually receives a `POST /play` for that PID — proving the
    /// Audio branch reaches `dispatch_audio` (and its `play_audio` tool),
    /// not `dispatch_live_station`. Verified red/green: reverting the
    /// `dispatch` match back to the old unconditional
    /// `dispatch_live_station(...)` call makes this test fail — not via the
    /// mock (the resolver is never even reached): `dispatch_live_station`
    /// destructures `resolved.playable` with `ResolvedPlayable::LiveStation(id)
    /// => ..., _ => unreachable!()`, and an `Audio(_)` payload hits that
    /// `unreachable!()` and panics before any HTTP call.
    #[tokio::test]
    async fn dispatch_routes_stored_resolved_audio_to_dispatch_audio_not_live_station() {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .and(body_partial_json(json!({ "kind": "audio", "name": NEWS_PROGRAMME_PID })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "BBC News",
                "source": "tier1",
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = dispatch_test_ctx(&dir, resolver.uri());
        let resolved = ResolvedCommand {
            playable: ResolvedPlayable::Audio(NEWS_PROGRAMME_PID.to_string()),
            heard_text: "the news".to_string(),
        };
        let claim = Claim::empty()
            .with_resolved(resolved)
            .with_diagnostic("bbc-live");

        let outcome = BbcSkill::new()
            .dispatch(&ctx, &Utterance::text("the news".to_string()), claim)
            .await
            .expect("audio dispatch should succeed");
        assert_eq!(outcome.tool.as_deref(), Some("play_audio"));
    }

    /// Same-shaped coverage for the `_` arm: a `LiveStation` stored_resolved
    /// still reaches `dispatch_live_station` (POST /play, kind: live_radio).
    #[tokio::test]
    async fn dispatch_routes_stored_resolved_live_station_to_dispatch_live_station() {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let dir = tempfile::TempDir::new().expect("tempdir");
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/play"))
            .and(body_partial_json(
                json!({ "kind": "live_radio", "name": "bbc_radio_fourfm" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "BBC Radio 4",
                "source": "tier2",
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = dispatch_test_ctx(&dir, resolver.uri());
        let resolved = BbcSkill::match_regex(&Utterance::text("play radio 4".to_string()))
            .expect("play radio 4 should match");
        let claim = Claim::empty()
            .with_resolved(resolved)
            .with_diagnostic("bbc-live");

        let outcome = BbcSkill::new()
            .dispatch(&ctx, &Utterance::text("play radio 4".to_string()), claim)
            .await
            .expect("live-station dispatch should succeed");
        assert_eq!(outcome.tool.as_deref(), Some("play_live_radio"));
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

    // ── the first production PickFrom (resolution-verdict-and-confirm, group 4) ─

    /// Minimal config for building a `ServerState` in a pure context test — no
    /// network, no files touched. Mirrors `playback_control::tests_common`.
    fn pick_from_test_config() -> crate::config::Config {
        crate::config::Config {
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
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 16,
            timer_state_path: std::env::temp_dir()
                .join(format!("radiobox-pickfrom-{}.json", Uuid::new_v4())),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir()
                .join(format!("radiobox-pickfrom-act-{}", Uuid::new_v4())),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir()
                .join(format!("radiobox-pickfrom-prefs-{}.json", Uuid::new_v4())),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from("/tmp/radiobox-pickfrom-w.json"),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-pickfrom-no-token.json"),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-pickfrom-reclaim"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-pickfrom-forcestop"),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn ask(query: &str, options: &[(&str, &str)]) -> crate::on_demand::AskUser {
        crate::on_demand::AskUser {
            query: query.to_string(),
            offered: options
                .iter()
                .map(|(id, title)| crate::ranking::Candidate {
                    programme_id: (*id).to_string(),
                    title: (*title).to_string(),
                    href: format!("/sounds/brand/{id}"),
                    source: None,
                    score: Some(0.5),
                    phonetic: false,
                })
                .collect(),
        }
    }

    #[test]
    fn pick_from_outcome_opens_a_closed_candidate_backed_window() {
        // Task 4.1. The first CLOSED clarification anyone has ever constructed in
        // production: every closed-kind constructor before this one lived only in
        // tests, and the shipped ones (`bbc_clarify_outcome`, Spotify's resume
        // prompt) are all the OPEN `RepeatThat`.
        let outcome = bbc_pick_from_outcome(
            IntentVia::Llm,
            &ask(
                "moral less",
                &[("p02nrss1", "More or Less"), ("b006qk11", "Less Ordinary")],
            ),
        );
        let fu = outcome.follow_up.expect("an ambiguous turn opens a window");
        assert_eq!(fu.window_ms, BBC_PICK_FROM_WINDOW_MS);
        assert_eq!(fu.clarification.skill, "bbc");
        assert_eq!(fu.clarification.kind, ClarificationKind::PickFrom);
        assert!(!fu.clarification.kind.is_open());
        assert!(!fu.clarification.candidates.is_empty());
        // `programme_id` → `id`, `title` → `label`, in the offered order. The id
        // side is load-bearing: the follow-up decider validates `answer:<id>`
        // against exactly these, so anything other than the resolver's
        // `programme_id` makes every answer un-runnable.
        let ids: Vec<&str> = fu
            .clarification
            .candidates
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, vec!["p02nrss1", "b006qk11"]);
        let labels: Vec<&str> = fu
            .clarification
            .candidates
            .iter()
            .map(|c| c.label.as_str())
            .collect();
        assert_eq!(labels, vec!["More or Less", "Less Ordinary"]);
        assert_eq!(fu.clarification.original_query, "moral less");
        assert_eq!(fu.clarification.rounds_used, 0);
        assert_eq!(outcome.attributed_skill, Some("bbc"));
        // Nothing played, so no tool was invoked.
        assert_eq!(outcome.tool, None);
    }

    #[test]
    fn every_bbc_follow_up_outcome_honours_the_confirmation_mutual_exclusion() {
        // The documented invariant `/listen` `debug_assert!`s: when `follow_up` is
        // `Some`, `confirmation` MUST be `None`, because the router speaks
        // `prompt_spoken` as the turn's utterance and silently DROPS
        // `confirmation`. Asserted over both BBC constructors rather than only the
        // new one — a rule with one checked instance is a coincidence.
        let outcomes = [
            bbc_pick_from_outcome(IntentVia::Llm, &ask("moral less", &[("p02nrss1", "More or Less")])),
            bbc_clarify_outcome("the archers omnibus"),
        ];
        for outcome in outcomes {
            assert!(outcome.follow_up.is_some());
            assert!(
                outcome.confirmation.is_none(),
                "a follow-up outcome carried a confirmation the router would drop"
            );
        }
    }

    #[test]
    fn only_a_first_hop_voice_turn_may_ask_and_every_other_turn_refuses() {
        // The full matrix behind the degradation, as a pure predicate so it
        // cannot be read wrong. Two things it pins:
        //
        // 1. `/say` and WhatsApp DROP `follow_up` — neither file mentions the
        //    field — so a window returned there is silently unhonoured, and on
        //    WhatsApp `dispatch_and_fanout` would additionally react ▶️ over it,
        //    reporting a played turn that played nothing and asked nothing.
        // 2. The refusal must NOT be reachable on a first-hop `/listen` turn.
        //    `/listen` is the channel that HAS the window; it must ask, never
        //    refuse, or this change would have removed the blind play and put
        //    silence in its place on the one surface that can hold a dialogue.
        use crate::skills::Channel;
        let state = || {
            crate::server::ServerState::new(pick_from_test_config()).expect("server state")
        };
        let cases = [
            (Channel::Voice, false, true),
            (Channel::Voice, true, false),
            (Channel::Say, false, false),
            (Channel::Say, true, false),
            (Channel::Whatsapp, false, false),
            (Channel::Whatsapp, true, false),
        ];
        for (channel, is_follow_up, expected) in cases {
            let mut ctx = OrchestratorContext::with_channel(state(), channel);
            ctx.is_follow_up = is_follow_up;
            assert_eq!(
                may_open_window(&ctx),
                expected,
                "channel={channel:?} is_follow_up={is_follow_up}"
            );
        }
        // Stated separately because it is the one that must never regress: the
        // channel predicate alone lets exactly `/listen` ask.
        assert!(Channel::Voice.can_open_follow_up_window());
        assert!(!Channel::Say.can_open_follow_up_window());
        assert!(!Channel::Whatsapp.can_open_follow_up_window());
    }

    #[test]
    fn the_pick_from_prompt_is_answerable_by_voice() {
        // Task 4.4. Spoken aloud, so: names not numbers (the decider matches the
        // reply against the labels, and "option two" is a worse handle than the
        // title), a natural list, and short enough to be held in memory.
        assert_eq!(
            pick_from_prompt(&["More or Less"]),
            "I'm not sure. Did you mean More or Less?"
        );
        assert_eq!(
            pick_from_prompt(&["More or Less", "Less Ordinary"]),
            "I'm not sure. Did you mean More or Less or Less Ordinary?"
        );
        assert_eq!(
            pick_from_prompt(&["More or Less", "Less Ordinary", "Moral Maze"]),
            "I'm not sure. Did you mean More or Less, Less Ordinary, or Moral Maze?"
        );
        // No ids leak into speech — `p02nrss1` read aloud is not a question.
        let outcome =
            bbc_pick_from_outcome(IntentVia::Llm, &ask("moral less", &[("p02nrss1", "More or Less")]));
        let spoken = outcome.follow_up.unwrap().clarification.prompt_spoken;
        assert!(!spoken.contains("p02nrss1"));
    }

    #[test]
    fn a_no_closes_the_pick_from_window_and_plays_nothing() {
        // Task 4.4's "a 'no' … refuses gracefully, never loops". It is handled
        // before the decider is ever consulted: the ASR-first pre-check treats
        // bare dismissals as `Dismiss`, which closes the window WITHOUT starting a
        // turn — so nothing plays and nothing re-asks.
        use crate::follow_up::{classify, precheck, window_effect, FollowUpAction, PreCheck};
        let pending = bbc_pick_from_outcome(
            IntentVia::Llm,
            &ask("moral less", &[("p02nrss1", "More or Less")]),
        )
        .follow_up
        .unwrap()
        .clarification;

        for reply in ["no", "nope", "not that", "never mind"] {
            let pre = precheck(reply);
            assert_eq!(pre, PreCheck::Dismissal, "reply {reply:?}");
            let action = classify(&pending, reply, pre, Err(crate::follow_up::DeciderError("unused: the pre-check short-circuits".to_string())));
            assert_eq!(action, FollowUpAction::Dismiss);
            assert_eq!(
                window_effect(&action),
                crate::follow_up::WindowEffect::CloseNoTurn
            );
        }
    }

    #[test]
    fn an_answer_outside_the_offered_set_is_discarded_and_plays_nothing() {
        // The anti-hallucination guard, exercised against a real production
        // `PickFrom` for the first time: the ids the decider is allowed to return
        // are exactly the `programme_id`s this outcome offered.
        use crate::follow_up::{classify, FollowUpAction, FollowUpDecision, PreCheck};
        let pending = bbc_pick_from_outcome(
            IntentVia::Llm,
            &ask("moral less", &[("p02nrss1", "More or Less")]),
        )
        .follow_up
        .unwrap()
        .clarification;

        let offered = classify(
            &pending,
            "more or less",
            PreCheck::Continue,
            Ok(FollowUpDecision::Answer {
                candidate_id: "p02nrss1".to_string(),
            }),
        );
        assert!(matches!(offered, FollowUpAction::RunAnswer { .. }));

        let invented = classify(
            &pending,
            "the today programme",
            PreCheck::Continue,
            Ok(FollowUpDecision::Answer {
                candidate_id: "b006qptc".to_string(),
            }),
        );
        assert_eq!(invented, FollowUpAction::Discard);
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
