//! Spotify skill — regex-claim on `\bspotify\b`, scoped LLM dispatch
//! against the warm gemma4:e4b chat surface with `tools=[play_spotify]`,
//! and a tool handler that searches Spotify, transfers to librespot,
//! and flips `current_provider = Spotify`.
//!
//! Routing shape (declared via the skill's `manifest()`):
//! - `claims_via_regex: true` — `claim` runs in the router's first phase
//!   on an exhaustive `\b(spotify|album|track|artist|playlist|podcast)\b` regex.
//! - `picker_advertised: false` — `\bspotify\b`-style utterances always
//!   claim before reaching the picker.
//! - `aggregator_order: Some(7)` — included in the aggregator as an
//!   ASR-degraded safety net: when `RADIOBOX_ASR_FALLBACK=gemma_text`
//!   (the test opt-in) the aggregator receives the placeholder
//!   transcript and must still be able to dispatch Spotify. See memory
//!   `feedback_add_play_spotify_to_aggregator` /
//!   `feedback_picker_as_overlay_not_replacement`. The aggregator path
//!   uses [`dispatch_play_spotify`] (a free function that goes through
//!   `ctx.state.spotify_client` directly, bypassing the `SpotifySkill`
//!   instance).
//!
//! Failure mapping (per `add-spotify-playback/design.md` D7):
//! - degraded → "Sorry, Spotify isn't authorised right now."
//! - zero search results → "I couldn't find anything for <query>."
//! - device not found (librespot offline) → "The kitchen speaker isn't
//!   online for Spotify."
//! - 5xx / unreachable → "Sorry, Spotify isn't reachable right now."
//! - LLM emits no tool call OR a non-`play_spotify` tool call → silent.
//! - LLM emits `play_spotify` with an empty structured query AND no
//!   freeform query (bare "play spotify") → F10
//!   (`.scratch/voice-reliability/05-spotify-entity-and-bare-play.md`):
//!   resume the last/active Spotify session if one exists (same
//!   warm-resume / cold-replay client calls as provider-named "resume
//!   Spotify"); with nothing to resume, open a spoken clarify follow-up
//!   ("What would you like to play on Spotify?") — a successful turn,
//!   NOT a validation failure.

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use radiobox_common::skill_prompts::{spotify_tools, SPOTIFY_PROMPT_FRAGMENT};
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    Claim, Clarification, ClarificationKind, Confirmation, FollowUp, IntentVia, Skill,
    SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{tools::ToolCall, Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tracing::warn;
use uuid::Uuid;

use super::OrchestratorContext;
use crate::confirmation::speak_error;
use crate::reclaim::RestartWait;
use crate::spotify::{
    classify_episode_selector, select_episode, show_id_from_uri, ContextKind, DeviceInfo,
    EpisodeSelector, Provider, SearchOutcome, SearchResult, SelectErr, SpotifyClient, SpotifyError,
    StructuredQuery, EPISODE_PAGE_LIMIT,
};

/// Device name we tell librespot to advertise; matched against
/// `/v1/me/player/devices` on every play (per design D2).
const DEVICE_NAME: &str = "Radiobox";

/// Scoped system prompt for the `play_spotify` LLM call.
///
/// Universal preamble (heard_text contract + wake-phrase rule from
/// `SHARED_FOOTER`) is included inline — pulling it in by reference would
/// drag the rest of `default_intent_prompt` along. Cross-skill rules
/// (bare-stop / bare-pause / timer-keyword) are deliberately absent:
/// `play_spotify` is the only tool on offer here.
pub(crate) const SPOTIFY_SCOPED_SYSTEM_PROMPT: &str = "\
You are the Spotify intent parser for a household kitchen voice assistant. The user wants to play music from their Spotify account. Emit exactly one tool call to `play_spotify`.

Extract STRUCTURED FIELDS from the utterance and pass them to the tool. The available fields are `track`, `album`, `artist`, `playlist`, `show`, `genre`, `year`, and a freeform `query` fallback. Strip the word 'spotify' / 'on spotify' suffix and filler words ('please', 'for me', 'would you', 'I want to', 'play', 'put on') from every field.

Field selection rules:
- `track` + `artist` — when the user says 'play <song> by <artist>'. Example: 'play running up that hill by placebo' → `track='running up that hill', artist='placebo'`.
- `album` + `artist` — when the user says 'play <album> by <artist>' or names an album. Example: 'play the white album by the beatles' → `album='white album', artist='the beatles'`.
- `artist` alone — when the user names only an artist. Example: 'play Blur' → `artist='Blur'`. 'play Charli XCX' → `artist='Charli XCX'`. 'play a-ha' → `artist='a-ha'`.
- `playlist` — when the user names a specific playlist. Example: 'play release radar' → `playlist='release radar'`. 'play Daily Mix 1' → `playlist='Daily Mix 1'`.
- `show` — when the user signals podcast intent via an explicit podcast marker (see below). Example: 'play the podcast Hard Fork' → `show='Hard Fork'`. 'play the Hard Fork podcast' → `show='Hard Fork'`. 'play Pivot podcast on Spotify' → `show='Pivot'`.
- `genre` (and `year` if mentioned) — when the user names a genre or mood. Example: 'play some jazz from the 60s' → `genre='jazz', year='1960-1969'`. 'put on some upbeat music' → `genre='upbeat'`.
- `query` — ONLY as a fallback when none of the structured fields fit (e.g. ambiguous descriptions). Leave empty when a structured field is set.

Explicit type markers (apply these BEFORE the 'X by Y' lexical-cue tiebreaker below):
- If the utterance contains 'the track <X>' or '<X> track', set `track=<X>` (and `artist=<Y>` if a 'by <Y>' clause is present). Example: 'play the track Wet Dream by Wet Leg' → track='Wet Dream', artist='Wet Leg'.
- If the utterance contains 'the album <X>' or '<X> album', set `album=<X>` (and `artist=<Y>` if a 'by <Y>' clause is present). Example: 'Hey jarvis play the Sam's Town Album on Spotify' → album='Sam's Town'.
- If the utterance contains 'the playlist <X>' or '<X> playlist', set `playlist=<X>`. Example: 'play the best of the Killers playlist on Spotify' → playlist='best of the Killers'.
- If the utterance contains 'the podcast <X>' or '<X> podcast' or 'the <X> podcast', set `show=<X>`. The marker noun 'podcast' is stripped. Also strip leading recency filler from `show`: remove leading 'latest', 'newest', or 'the' before setting the field value. Example: 'play the latest Hard Fork podcast' → show='Hard Fork' (NOT 'latest Hard Fork'). 'play the newest Pivot podcast on Spotify' → show='Pivot'. There is no `by <Y>` clause for podcasts — pass any trailing clause (e.g. host name) through as part of the show name. Example: 'play the podcast Hard Fork' → show='Hard Fork'. 'play the Hard Fork podcast' → show='Hard Fork'. 'play Pivot podcast on Spotify' → show='Pivot'.
The marker noun itself ('track' / 'album' / 'playlist' / 'podcast') is stripped from every field value.

Episode selector (only alongside a podcast `show`): when the user names WHICH episode to play — a position ('previous', 'next', 'first', 'second', 'episode 5', a bare number) or a relative date ('yesterday', 'Monday', 'last week') — set `episode` to that selector token VERBATIM, stripped of the filler words 'the', 'episode', and 'one'. Examples: 'play the previous Hard Fork' → show='Hard Fork', episode='previous'. 'play episode 5 of Hard Fork' → show='Hard Fork', episode='5'. 'play yesterday's Pivot' → show='Pivot', episode='yesterday'. 'play Monday's Pivot' → show='Pivot', episode='Monday'. Leave `episode` UNSET for a bare podcast request like 'play the podcast Hard Fork'.

When the user says 'X by Y' and NO explicit type marker is present, decide whether X is a track or album by lexical cues: short phrase / song title shape → `track`; album-ish phrasing ('the white album', 'OK Computer', a known album name) → `album`. When in doubt, prefer `track`.

If the user said only the word 'spotify' with no extractable target, emit `play_spotify` with NO structured fields and an empty `query` — the orchestrator handles the prompt-for-target case.

Do not respond with prose — call the tool.

Other rules:
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

/// Case-insensitive, word-bounded match on the Spotify keyword set.
///
/// Originally just `\bspotify\b` (per `project_spotify_disambiguation` —
/// the family-taught keyword avoids classifier retrain on the unbounded
/// BBC/Spotify name-collision surface). Extended to `album|track|artist|
/// playlist` because BBC's voice surface effectively never uses those
/// nouns — they're music-account concepts. Net effect: "play that
/// album" / "play a Charli XCX track" / "play some Charli XCX" all
/// claim Spotify without needing the literal word "spotify".
///
/// Further extended to `podcast` (per `add-spotify-podcasts` D2): the
/// word "podcast" adjacent to a name signals Spotify resume semantics —
/// the user wants Connect-side resume, not a BBC programme lookup. The
/// keywords `show` and `episode` are deliberately absent: `show`
/// false-matches imperative utterances like "show me the weather" and
/// "show me the news"; `episode` has no useful surface without
/// specific-episode-lookup support (out of scope).
///
/// Trade-off: if BBC ever introduces a programme whose name contains
/// one of these words (e.g. "The Album Show" or "The Podcast"), it'd be
/// mis-claimed. Today the household's BBC vocabulary doesn't collide;
/// revisit if `activations` shows real mis-routes.
static SPOTIFY_CLAIM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(spotify|album|track|artist|playlist|podcast)\b")
        .expect("compile spotify claim regex")
});

pub fn claim_regex_matches(text: &str) -> bool {
    SPOTIFY_CLAIM_RE.is_match(text)
}

pub struct SpotifySkill {
    spotify: Arc<SpotifyClient>,
    current_provider: Arc<RwLock<Provider>>,
}

impl SpotifySkill {
    pub fn new(spotify: Arc<SpotifyClient>, current_provider: Arc<RwLock<Provider>>) -> Self {
        Self {
            spotify,
            current_provider,
        }
    }
}

/// Spotify is claim-only on `\bspotify\b`; NOT picker-advertised (the
/// keyword claim always wins in phase 1). IS in the aggregator at the
/// end of the union as an ASR-degraded safety net (see
/// `feedback_add_play_spotify_to_aggregator`).
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: Some(7),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for SpotifySkill {
    fn id(&self) -> &'static str {
        "spotify"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        // Intentionally short — not advertised to the picker; this only
        // appears in diagnostic logs.
        "play music from Spotify (regex-claimed on 'spotify')"
    }

    /// SpotifySkill is claim-only; `try_dispatch` is unreachable in
    /// practice (the router calls `claim` then `dispatch`). Returning
    /// `None` here ensures that if the legacy path is ever invoked it
    /// falls through to the aggregator (which won't see `play_spotify`
    /// in its tool list, so Spotify stays unreachable on that path —
    /// per the skill-routing spec).
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    /// Cheap probe: case-insensitive `\bspotify\b`. No LLM, no I/O.
    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        if claim_regex_matches(&utt.text) {
            Some(Claim::empty().with_diagnostic("spotify-keyword"))
        } else {
            None
        }
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        // Cheap fast-fail: if the client is degraded at this moment,
        // skip the LLM call entirely and speak the auth error.
        if let Some(reason) = self.spotify.is_degraded().await {
            warn!(target: "spotify", reason, "play_spotify dispatch aborted — client degraded");
            return Err(speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_unauthorised",
                SPOTIFY_NOT_AUTHORISED,
            )
            .await);
        }

        // Scoped LLM call: `tools=[play_spotify]` only.
        let input = Input::text(utt.text.clone());
        let cfg = VoiceConfig::for_intent();
        let scoped_tools = spotify_tools();
        // Scoped skill (1 tool): `think: false`.
        let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
        let intent_span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
            .attr("scope", "scoped")
            .attr("skill", self.id())
            .attr("model", cfg.model.as_str());
        let chat_result = ollama::chat(
            &input,
            &cfg,
            SPOTIFY_SCOPED_SYSTEM_PROMPT,
            &scoped_tools,
            false,
        )
        .await;
        intent_span.end(chat_result.is_ok());
        let tool_call = match chat_result {
            Ok(c) => c,
            Err(err) => {
                let kind = classify_voice_error(&err);
                return Err(SkillFailure::new(kind, err.to_string()).with_tool("play_spotify"));
            }
        };

        if tool_call.name != "play_spotify" {
            // LLM returned a different tool name — silent (D7).
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!(
                    "spotify scoped dispatch returned non-spotify tool: {}",
                    tool_call.name
                ),
            )
            .silent()
            .with_tool("play_spotify"));
        }

        let q = extract_structured_query(&tool_call);
        let heard_text = tool_call
            .arguments
            .get("heard_text")
            .and_then(Value::as_str)
            .unwrap_or(&utt.text)
            .to_string();

        self.play_spotify_handler(ctx, q, &heard_text).await
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        // Contributes to the aggregator union so audio-only / ASR-
        // degraded turns can still reach Spotify (the regex-claimed
        // primary path is unaffected). See `feedback_add_play_spotify_to_aggregator`.
        Some(SPOTIFY_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        spotify_tools()
    }
}

impl SpotifySkill {
    /// `play_spotify` tool handler — invoked once the LLM picked the
    /// tool. Validates the structured query, searches Spotify, looks
    /// up the librespot device, transfers + plays the context, and
    /// flips `current_provider = Spotify` on success.
    pub async fn play_spotify_handler(
        &self,
        ctx: &OrchestratorContext,
        q: StructuredQuery,
        heard_text: &str,
    ) -> Result<SkillOutcome, SkillFailure> {
        resolve_and_play(
            ctx,
            &self.spotify,
            &self.current_provider,
            q,
            heard_text,
            IntentVia::Llm,
        )
        .await
    }
}

/// Shared resolve→play composition for both Spotify entry points: the
/// regex-claim [`SpotifySkill::play_spotify_handler`] and the aggregator
/// [`dispatch_play_spotify`]. Takes the client/provider handles directly
/// so it is agnostic to whether they came from a live `SpotifySkill`
/// instance (`&self.spotify`) or from `ctx.state`. The two entry points
/// stay as thin wrappers (one is a `&self` method, the other a free
/// function reading `ctx.state`); only this genuinely-shared middle is
/// deduplicated. See `add-spotify-podcast-latest` design D3.
///
/// Steps: validate non-empty → structured search → device lookup →
/// transfer + play → flip `current_provider = Spotify`. Errors map via
/// the shared [`map_spotify_error_ctx`].
async fn resolve_and_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    current_provider: &RwLock<Provider>,
    q: StructuredQuery,
    heard_text: &str,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if q.is_empty() {
        // No structured field AND no freeform query — bare "play spotify"
        // (F10). Resume the last/active session rather than treating this
        // as a validation error (D7 superseded — see
        // `.scratch/voice-reliability/05-spotify-entity-and-bare-play.md`
        // and `openspec/changes/spotify-bare-play-resume/`).
        return match try_resume_bare_play(ctx, spotify).await {
            Ok(Some(_name)) => {
                *current_provider.write().await = Provider::Spotify;
                ctx.state
                    .conversation
                    .note_provider_playing(Provider::Spotify)
                    .await;
                Ok(SkillOutcome {
                    via,
                    tool: Some("play_spotify".to_string()),
                    result: json!({
                        "action": "resume_session",
                        "state": "playing",
                        "heard_text": heard_text,
                    }),
                    confirmation: Some(Confirmation::text(SPOTIFY_RESUME_CONFIRMATION)),
                    activation_args: json!({ "action": "resume_session" }),
                    attributed_skill: Some("spotify"),
                    follow_up: None,
                })
            }
            Ok(None) => Ok(spotify_bare_play_clarify_outcome(via, heard_text)),
            Err(failure) => Err(failure),
        };
    }
    let label = q.display_label();

    // 1. Structured search. The builder serialises filled fields into
    //    Spotify's `q=field:"value"` syntax and selects `type=` to
    //    match the dominant field. resolve_outcome then picks per the
    //    cascade (track → album → playlist → fallback heuristic).
    //    `search_structured` itself runs the fallback ladder (F6 —
    //    `.scratch/voice-reliability/05-spotify-entity-and-bare-play.md` /
    //    `openspec/changes/spotify-search-fallback-ladder/`): a structured
    //    Empty is retried once as a free-text search against the same
    //    `type=` before this call returns Empty, so this site stays a
    //    single call regardless.
    let outcome = match spotify.search_structured(&q).await {
        Ok(o) => o,
        Err(err) => return Err(map_spotify_error_ctx(ctx, err, &label).await),
    };
    let search = match outcome {
        SearchOutcome::Pick(r) => r,
        SearchOutcome::Empty => {
            return Err(map_spotify_error_ctx(
                ctx,
                SpotifyError::NoResults {
                    query: label.clone(),
                },
                &label,
            )
            .await);
        }
    };

    // 1b. Show → episode resolution. With no `episode` selector this is
    //     the latest-episode default (add-spotify-podcast-latest D1):
    //     "play the podcast X" plays the most-recent episode. With a
    //     selector present it resolves the chosen episode by ordinal or
    //     relative date (add-spotify-episode-selector). On lookup failure
    //     or no episodes, falls back to the show pick itself (played via
    //     `context_uri`) so the play still starts. When a selector is
    //     present but resolves nothing, this speaks a specific error and
    //     returns `Err` — it does NOT silently fall back to latest (D5).
    let search = match resolve_show_episode(ctx, spotify, search, q.episode.as_deref()).await {
        Ok(s) => s,
        Err(failure) => return Err(failure),
    };

    // 2+3. Device lookup (reclaim-on-miss) → transfer + play (drift-recovery
    //    on transfer 5xx). Shared with the bare-play cold-replay leg
    //    (`try_resume_bare_play`) via `lookup_device_and_play` — see F10
    //    (`openspec/changes/spotify-bare-play-resume/`): a bare "play
    //    spotify" that falls back to replaying this orchestrator's own
    //    per-provider memory gets the SAME hijack/drift recovery treatment
    //    as an entity-ful play, not a bare terminal error.
    lookup_device_and_play(ctx, spotify, &search, &label).await?;

    // 4. Provider switch (D1).
    *current_provider.write().await = Provider::Spotify;
    ctx.state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;

    // Per-provider memory for "resume Spotify". Warm resume (Connect) keeps
    // position for the common case, so position_ms starts `None`; a cold
    // replay restarts the context. See provider-named-resume design D1.
    *ctx.state.last_spotify.write().await = Some(crate::server::LastSpotify {
        uri: search.uri.clone(),
        kind: search.kind.clone(),
        name: search.name.clone(),
        position_ms: None,
    });

    // Best-effort: match the A10 speaker EQ to the content (podcast → speech).
    ctx.state
        .apply_content_eq(crate::eq::classify_spotify(&search.kind))
        .await;

    let context_type = search.kind.as_str();
    let result = json!({
        "context_type": context_type,
        "context_uri": search.uri,
        "context_name": search.name,
        "device_name": DEVICE_NAME,
        "state": "playing",
        "heard_text": heard_text,
    });

    Ok(SkillOutcome {
        via,
        tool: Some("play_spotify".to_string()),
        result,
        // Music is the ack — no spoken confirmation (per design / proposal).
        confirmation: None,
        activation_args: json!({
            "query": label,
            "context_type": context_type,
            "context_uri": search.uri,
            "context_name": search.name,
        }),
        attributed_skill: Some("spotify"),
        follow_up: None,
    })
}

/// Device lookup by name (D2 — no cached id) → reclaim-on-miss → transfer +
/// play → drift-recovery-on-transfer-5xx. Extracted from `resolve_and_play`
/// so the bare-play cold-replay leg (`try_resume_bare_play`) gets the SAME
/// hijack/drift recovery treatment as an entity-ful play, per the
/// `spotify-speaker-reclaim` requirement's scope ("a user-initiated
/// `play_spotify`" — not narrowed to entity-ful plays) — see F10
/// (`openspec/changes/spotify-bare-play-resume/`).
///
/// Note on scope: a 404 at the *play* step (after a device WAS just
/// enumerated) surfaces as `SpotifyError::DeviceNotFound` and
/// `map_spotify_error_ctx` speaks the offline error WITHOUT a reclaim. This
/// is deliberate (and spec-aligned): reclaim is scoped to the device-
/// *lookup* miss (`Ok(None)` — the device is absent from
/// `/v1/me/player/devices`, the takeover symptom the spec describes). A 404
/// at play time means a fresh takeover in the lookup→play window is an
/// independent, rarer race; reclaiming here would restart librespot after
/// we already retried once and risks a reclaim→retry→404 loop. Left as the
/// terminal spoken error.
///
/// A transfer 5xx, by contrast, IS recovered here: against a listed device
/// it is the listed-but-drifted librespot signature
/// (spotify-connect-drift-recovery), and after a reclaim it is the dying
/// pre-restart process losing the race (spotify-speaker-reclaim). Either
/// way `recover_drifted_play` restarts librespot (or resumes the reclaim
/// window) and retries the play exactly once more — at most two play
/// attempts per turn.
async fn lookup_device_and_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    search: &SearchResult,
    label: &str,
) -> Result<(), SkillFailure> {
    let (device, reclaim_window) = match spotify.lookup_device_by_name(DEVICE_NAME).await {
        Ok(Some(d)) => (d, None),
        Ok(None) => {
            // No `Radiobox` in the kitchen account's device list — likely a
            // Spotify Connect takeover by another household account, which
            // rebinds librespot to their account and evicts the kitchen one.
            // Every path through here is a user-initiated play (background
            // audio-ducking pause/unpause never reach here), so attempt a
            // reclaim of the kitchen Connect device and, if it re-registers
            // within the timeout, retry the play. The reclaim window is
            // kept: a transfer 5xx on the retried play resumes polling
            // within it for one further retry (librespot-drift-auto-recovery
            // D3). The spoken offline error is the terminal fallback when
            // reclaim does not restore the device. See `spotify-speaker-reclaim`.
            match reclaim_kitchen_device_with_window(ctx).await {
                Some((d, window)) => (d, Some(window)),
                None => {
                    return Err(speak_silent_failure(
                        ctx,
                        SkillFailureKind::ResolveFailed,
                        "spotify_device_not_found",
                        SPOTIFY_SPEAKER_OFFLINE,
                    )
                    .await);
                }
            }
        }
        Err(err) => return Err(map_spotify_error_ctx(ctx, err, label).await),
    };

    // Pass `search.kind` so play_context picks the right body shape
    // (uris=[...] for Track/Episode, context_uri=... for everything else).
    if let Err(err) = spotify
        .play_context(&search.uri, &search.kind, &device)
        .await
    {
        match err {
            SpotifyError::TransferFailed { .. } => {
                recover_drifted_play(ctx, spotify, search, reclaim_window, label, err).await?;
            }
            other => return Err(map_spotify_error_ctx(ctx, other, label).await),
        }
    }
    Ok(())
}

/// How long the bare "play spotify" clarify follow-up window stays open.
/// Mirrors `BBC_FOLLOWUP_WINDOW_MS` (bbc.rs).
const SPOTIFY_CLARIFY_FOLLOWUP_WINDOW_MS: u64 = 10_000;

/// Bare "play spotify" (empty [`StructuredQuery`]) — try to resume the
/// last/active Spotify session (F10). Deliberately rides the SAME client
/// calls the librespot drift-recovery work uses rather than building new
/// session-state machinery (see
/// `.scratch/librespot-connect-session-drift/`). NOTE: this duplicates the
/// warm/cold/seek shape of `playback_ops::resume::resume_spotify` (used by
/// the "resume Spotify" voice command / MCP path) rather than sharing a
/// single helper — see the "known duplication" note in
/// `openspec/changes/spotify-bare-play-resume/proposal.md` for why.
///
/// 1. Warm resume (`PUT /v1/me/player/play`, no body) — this IS the live
///    Spotify Web API player-state check: it succeeds against whatever
///    context/track the account currently has active, and 404s
///    (`NoActiveSession` / `DeviceNotFound`) when there is nothing to
///    resume. A 404 here is ambiguous between "no session" and "the kitchen
///    device is hijacked" — deliberately NOT disambiguated at this step;
///    both fall through to step 2, where a hijack is a device-lookup miss
///    and gets the real reclaim treatment.
/// 2. On a 404, fall back to a cold replay of this orchestrator's own
///    per-provider memory (`ctx.state.last_spotify`, written on every
///    successful play — see D1 above) via [`lookup_device_and_play`] — the
///    SAME device-lookup/reclaim-on-miss/transfer+play/drift-recovery-on-5xx
///    sequence the entity-ful play path uses (`spotify-speaker-reclaim`'s
///    requirement is scoped to "a user-initiated `play_spotify`", not
///    narrowed to entity-ful plays, so a bare play must recover identically).
/// 3. No live session AND no local memory at all → `Ok(None)` — nothing to
///    resume; the caller opens a clarify follow-up rather than erroring.
///    This is the ONLY case that clarifies: once there IS a remembered
///    context, every failure mode of trying to reach it (device hijacked
///    and reclaim fails, transfer keeps 5xxing after drift recovery, or any
///    other Spotify API error) is a genuine, disclosed failure — mapped via
///    the same spoken errors the entity-ful path uses — never silently
///    downgraded to "unsure".
async fn try_resume_bare_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
) -> Result<Option<String>, SkillFailure> {
    match spotify.resume().await {
        Ok(()) => {
            let name = ctx
                .state
                .last_spotify
                .read()
                .await
                .as_ref()
                .map(|last| last.name.clone())
                .unwrap_or_else(|| "Spotify".to_string());
            return Ok(Some(name));
        }
        Err(SpotifyError::NoActiveSession) | Err(SpotifyError::DeviceNotFound { .. }) => {}
        Err(other) => return Err(map_spotify_error_ctx(ctx, other, "Spotify").await),
    }

    let last = ctx.state.last_spotify.read().await.clone();
    let Some(last) = last else {
        return Ok(None);
    };

    let search = SearchResult {
        uri: last.uri.clone(),
        name: last.name.clone(),
        kind: last.kind.clone(),
    };
    lookup_device_and_play(ctx, spotify, &search, "Spotify").await?;

    if let Some(pos_ms) = last.position_ms {
        if let Ok(ms) = u32::try_from(pos_ms) {
            if let Err(err) = spotify.seek_to_position_ms(ms).await {
                warn!(
                    target: "spotify",
                    error = %err,
                    "bare-play cold replay seek failed; playing from start"
                );
            }
        }
    }
    Ok(Some(last.name))
}

/// Build the bare-play clarify outcome: a successful turn that OPENS a
/// no-wake follow-up window rather than a validation failure (F10).
/// `confirmation: None` — the `/listen` executor speaks `prompt_spoken`.
/// Open prompt (`RepeatThat`, no candidates) — mirrors `bbc_clarify_outcome`,
/// including threading `heard_text` through as the clarification's
/// `original_query` (and into `result`/`activation_args`) so the nightly
/// turn audit can see what was actually said.
fn spotify_bare_play_clarify_outcome(via: IntentVia, heard_text: &str) -> SkillOutcome {
    let clarification = Clarification {
        skill: "spotify".to_string(),
        kind: ClarificationKind::RepeatThat,
        candidates: Vec::new(),
        original_query: heard_text.to_string(),
        prompt_spoken: SPOTIFY_PROMPT_FOR_TARGET.to_string(),
        rounds_used: 0,
    };
    SkillOutcome {
        via,
        tool: None,
        result: json!({ "clarify": true, "heard_text": heard_text }),
        confirmation: None,
        activation_args: json!({ "action": "clarify", "heard_text": heard_text }),
        attributed_skill: Some("spotify"),
        follow_up: Some(FollowUp {
            window_ms: SPOTIFY_CLARIFY_FOLLOWUP_WINDOW_MS,
            clarification,
        }),
    }
}

/// User-initiated Spotify play found no `Radiobox` device (or the reclaim
/// voice command was invoked) — drive a reclaim of the kitchen Connect device
/// and return it once it re-registers in the kitchen account's device list, or
/// `None` if reclaim is disabled or does not restore the device within the
/// timeout.
///
/// Shared by the auto-reclaim play path ([`resolve_and_play`]) and the explicit
/// reclaim voice command so both drive the identical signal-then-poll cycle
/// through [`crate::reclaim::ReclaimClient`]: it signals the privilege-separated
/// host trigger (which restores the kitchen credential blob and restarts
/// librespot) and polls `GET /v1/me/player/devices` for `Radiobox`.
pub(crate) async fn reclaim_kitchen_device(ctx: &OrchestratorContext) -> Option<DeviceInfo> {
    reclaim_kitchen_device_with_window(ctx)
        .await
        .map(|(device, _)| device)
}

/// [`reclaim_kitchen_device`] plus the [`RestartWait`] window the device was
/// recovered in, so the play path can resume polling within the same window
/// if the retried play's transfer 5xxs (librespot-drift-auto-recovery D3).
async fn reclaim_kitchen_device_with_window(
    ctx: &OrchestratorContext,
) -> Option<(DeviceInfo, RestartWait)> {
    let window = ctx.state.reclaim.begin_restart_wait().await?;
    let spotify = ctx.state.spotify_client.clone();
    let device = window
        .wait_for(move || {
            let spotify = spotify.clone();
            async move {
                spotify
                    .lookup_device_by_name(DEVICE_NAME)
                    .await
                    .ok()
                    .flatten()
            }
        })
        .await?;
    Some((device, window))
}

/// A user-initiated play's transfer 5xx'd — recover by restarting librespot
/// and retrying the play exactly once more within a bounded window
/// (spotify-connect-drift-recovery / spotify-speaker-reclaim).
///
/// Two arrivals:
/// - `reclaim_window: Some(_)` — the play was already the post-reclaim retry
///   and its transfer hit the dying pre-restart librespot (the 2026-07-11
///   race). Resume polling the SAME window (restart already in flight via the
///   reclaim trigger) and retry once more; on expiry speak the offline error.
/// - `reclaim_window: None` — the device was listed but drifted. Signal the
///   restart-only force-stop trigger (credentials are fine — this is drift,
///   not hijack, so the credential-restoring reclaim oneshot is the wrong
///   tool; D4) and wait on a fresh reclaim-shaped window; on expiry speak the
///   unreachable error.
async fn recover_drifted_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    search: &SearchResult,
    reclaim_window: Option<RestartWait>,
    label: &str,
    original_err: SpotifyError,
) -> Result<(), SkillFailure> {
    let from_reclaim = reclaim_window.is_some();
    let window = match reclaim_window {
        Some(window) => Some(window),
        None => begin_drift_restart(ctx).await,
    };
    let Some(window) = window else {
        // Force-stop disabled (e.g. dev VM) or the sentinel write failed —
        // no recovery possible; map the transfer failure as before.
        return Err(map_spotify_error_ctx(ctx, original_err, label).await);
    };

    warn!(
        target: "spotify",
        error = %original_err,
        from_reclaim,
        "transfer failed — waiting for librespot restart, then retrying the play once"
    );
    let device = window
        .wait_for(|| async {
            spotify
                .lookup_device_by_name(DEVICE_NAME)
                .await
                .ok()
                .flatten()
        })
        .await;
    match device {
        Some(device) => match spotify
            .play_context(&search.uri, &search.kind, &device)
            .await
        {
            Ok(()) => Ok(()),
            Err(err) if from_reclaim => {
                // Spec (spotify-speaker-reclaim): the final retry failing is
                // the reclaim path's terminal fallback — the offline error.
                warn!(target: "spotify", error = %err, "post-reclaim final retry failed");
                Err(speak_silent_failure(
                    ctx,
                    SkillFailureKind::ResolveFailed,
                    "spotify_device_not_found",
                    SPOTIFY_SPEAKER_OFFLINE,
                )
                .await)
            }
            Err(err) => Err(map_spotify_error_ctx(ctx, err, label).await),
        },
        None if from_reclaim => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::ResolveFailed,
            "spotify_device_not_found",
            SPOTIFY_SPEAKER_OFFLINE,
        )
        .await),
        None => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::Internal,
            "spotify_unreachable",
            SPOTIFY_UNREACHABLE,
        )
        .await),
    }
}

/// Signal the restart-only force-stop host trigger for listed-but-drifted
/// recovery and return the completion-stamp wait window, or `None` when the
/// trigger is disabled or the sentinel write fails. On
/// [`crate::forcestop::SignalOutcome::Cooldown`] the window anchors to the
/// prior signal's wall time — that signal's restart is the one in flight.
async fn begin_drift_restart(ctx: &OrchestratorContext) -> Option<RestartWait> {
    // Captured BEFORE the sentinel write so the host completion stamp always
    // compares strictly later.
    let signal_wall = std::time::SystemTime::now();
    match ctx.state.forcestop.signal().await {
        Ok(outcome) if outcome.stopping() => {
            let wall = if outcome == crate::forcestop::SignalOutcome::Cooldown {
                ctx.state
                    .forcestop
                    .last_signal_wall()
                    .await
                    .unwrap_or(signal_wall)
            } else {
                signal_wall
            };
            Some(ctx.state.reclaim.restart_wait_from(wall))
        }
        Ok(_) => None,
        Err(e) => {
            warn!(target: "spotify", error = %e, "failed to signal drift restart trigger");
            None
        }
    }
}

/// Aggregator-path Spotify dispatch. Used by [`dispatch_resolved`] when
/// the LLM picks `play_spotify` from the union (i.e. the ASR-degraded
/// safety net path). Mirrors [`SpotifySkill::play_spotify_handler`] but
/// reads its dependencies from `ctx.state` so it doesn't need a live
/// `SpotifySkill` instance.
///
/// [`dispatch_resolved`]: crate::skills::llm_fallthrough::dispatch_resolved
pub(crate) async fn dispatch_play_spotify(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let q = match &resolved.playable {
        ResolvedPlayable::PlaySpotify {
            track,
            album,
            artist,
            playlist,
            show,
            genre,
            year,
            episode,
            query,
        } => StructuredQuery {
            track: track.clone(),
            album: album.clone(),
            artist: artist.clone(),
            playlist: playlist.clone(),
            show: show.clone(),
            genre: genre.clone(),
            year: year.clone(),
            episode: episode.clone(),
            query: query.clone(),
        },
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_play_spotify called with non-spotify playable: {other:?}"),
            )
            .with_tool("play_spotify"));
        }
    };

    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
        warn!(target: "spotify", reason, "aggregator play_spotify aborted — client degraded");
        return Err(speak_silent_failure(
            ctx,
            SkillFailureKind::Internal,
            "spotify_unauthorised",
            SPOTIFY_NOT_AUTHORISED,
        )
        .await);
    }

    resolve_and_play(
        ctx,
        &ctx.state.spotify_client,
        &ctx.state.current_provider,
        q,
        &resolved.heard_text,
        via,
    )
    .await
}

/// Expand a resolved Spotify show pick to its latest episode.
///
/// If `search.kind` is not [`ContextKind::Show`], the pick is returned
/// unchanged (pass-through for tracks, albums, artists, playlists, and
/// already-resolved episodes).
///
/// For a show pick, extracts the show ID from `search.uri` and calls
/// [`SpotifyClient::latest_episode`]. On success the episode `SearchResult`
/// is returned; on any failure (transport error, 5xx, empty episode list,
/// or malformed URI) the original show pick is returned unchanged so the
/// caller can still start playback via `context_uri` (per design D1 —
/// fail-open rather than blocking the play entirely).
pub(crate) async fn expand_show_to_latest_episode(
    spotify: &SpotifyClient,
    search: SearchResult,
) -> SearchResult {
    if search.kind != ContextKind::Show {
        return search;
    }
    let Some(show_id) = show_id_from_uri(&search.uri) else {
        warn!(
            target: "spotify",
            uri = %search.uri,
            "expand_show_to_latest_episode: malformed show URI — falling back to show pick"
        );
        return search;
    };
    match spotify.latest_episode(show_id).await {
        Ok(Some(episode)) => episode,
        Ok(None) => {
            warn!(
                target: "spotify",
                show_id,
                "expand_show_to_latest_episode: no episodes found — falling back to show pick"
            );
            search
        }
        Err(err) => {
            warn!(
                target: "spotify",
                show_id,
                error = %err,
                "expand_show_to_latest_episode: episode lookup failed — falling back to show pick"
            );
            search
        }
    }
}

/// Resolve a show pick to the episode to play, honouring an optional
/// `episode` selector (add-spotify-episode-selector task 4.1).
///
/// - Non-show pick, or no selector → the latest-episode default via
///   [`expand_show_to_latest_episode`] (unchanged add-spotify-podcast-latest
///   behaviour).
/// - Unclassifiable selector token → also the latest default (the spec
///   treats an unrecognised token as "no selector").
/// - Classified selector → fetch one page, read `currently-playing` only on
///   the relative-ordinal path, and [`select_episode`]. A resolved episode
///   becomes the play target; a `SelectErr` is mapped to a spoken `Err`
///   (no play, no silent latest-fallback — D5).
/// - Episode-list lookup failure or an empty page → fall back to the show
///   pick itself (`context_uri`), the same lookup-failure fallback the
///   no-selector path uses.
async fn resolve_show_episode(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    search: SearchResult,
    episode: Option<&str>,
) -> Result<SearchResult, SkillFailure> {
    match resolve_show_episode_pick(spotify, search, episode, today_local()).await {
        Ok(pick) => Ok(pick),
        // A selector was present but resolved nothing — speak a specific
        // error and do NOT play (D5). The two messages are the only
        // spoken outcomes; the play call below is never reached.
        Err(SelectorMiss::CoarsePrecision) => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::ResolveFailed,
            "spotify_episode_coarse_precision",
            SPOTIFY_EPISODE_COARSE_PRECISION,
        )
        .await),
        Err(SelectorMiss::NotFound) => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::ResolveFailed,
            "spotify_episode_not_found",
            SPOTIFY_EPISODE_NOT_FOUND,
        )
        .await),
    }
}

/// A selector resolved no playable episode. Mapped to a spoken response by
/// the ctx-aware [`resolve_show_episode`] wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectorMiss {
    /// → "I couldn't find that episode."
    NotFound,
    /// → "I can't pick an episode by day for that show."
    CoarsePrecision,
}

/// Ctx-free core of the show→episode resolution. `today` is injected so the
/// relative-date path is deterministic under test. Returns the
/// `SearchResult` to play (a resolved episode, or — on lookup failure /
/// empty page — the original show pick for the `context_uri` fallback), or
/// a [`SelectorMiss`] when an explicit selector matched nothing.
///
/// This is the genuinely-shared resolution both entry points reach through
/// `resolve_and_play`, so the wiremock matrix below covers the regex-claim
/// handler and the aggregator `dispatch_play_spotify` path identically.
pub(crate) async fn resolve_show_episode_pick(
    spotify: &SpotifyClient,
    search: SearchResult,
    episode: Option<&str>,
    today: chrono::NaiveDate,
) -> Result<SearchResult, SelectorMiss> {
    let selector_token = episode.map(str::trim).filter(|s| !s.is_empty());
    // Only a show pick with a non-empty selector takes the selector path.
    let Some(token) = selector_token.filter(|_| search.kind == ContextKind::Show) else {
        return Ok(expand_show_to_latest_episode(spotify, search).await);
    };

    let selector = classify_episode_selector(token);
    if matches!(selector, EpisodeSelector::Unrecognised) {
        // Unclassifiable token → "no selector" → default latest (spec).
        return Ok(expand_show_to_latest_episode(spotify, search).await);
    }

    let Some(show_id) = show_id_from_uri(&search.uri) else {
        // A real Show pick always parses; an explicit selector on a
        // malformed URI can't be resolved, so speak rather than guess.
        warn!(
            target: "spotify",
            uri = %search.uri,
            "resolve_show_episode: malformed show URI with selector — not-found"
        );
        return Err(SelectorMiss::NotFound);
    };

    let episodes = match spotify.list_episodes(show_id, EPISODE_PAGE_LIMIT).await {
        Ok(eps) if !eps.is_empty() => eps,
        // Empty page / lookup failure → show-context fallback (the play
        // still starts). This is the carved-out lookup-failure fallback,
        // distinct from a selector that resolves nothing.
        Ok(_) => {
            warn!(
                target: "spotify",
                show_id,
                "resolve_show_episode: no episodes — falling back to show context"
            );
            return Ok(search);
        }
        Err(err) => {
            warn!(
                target: "spotify",
                show_id,
                error = %err,
                "resolve_show_episode: episode list lookup failed — falling back to show context"
            );
            return Ok(search);
        }
    };

    // Read the playing cursor only on the relative-ordinal path (D3).
    let playing_index = if matches!(selector, EpisodeSelector::RelativeOrdinal(_)) {
        match spotify.currently_playing_uri().await {
            Ok(Some(uri)) => episodes.iter().position(|e| e.uri == uri),
            Ok(None) => None,
            Err(err) => {
                warn!(target: "spotify", error = %err, "resolve_show_episode: currently-playing read failed");
                None
            }
        }
    } else {
        None
    };

    match select_episode(&episodes, &selector, playing_index, today) {
        Ok(ep) => Ok(SearchResult {
            uri: ep.uri.clone(),
            name: ep.name.clone(),
            kind: ContextKind::Episode,
        }),
        Err(SelectErr::CoarsePrecision) => Err(SelectorMiss::CoarsePrecision),
        Err(SelectErr::OutOfRange)
        | Err(SelectErr::NothingPlaying)
        | Err(SelectErr::NoEpisodeOnOrBeforeDate) => Err(SelectorMiss::NotFound),
    }
}

/// Today's date in the household's local timezone, for relative-date
/// episode selection.
fn today_local() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

async fn map_spotify_error_ctx(
    ctx: &OrchestratorContext,
    err: SpotifyError,
    query: &str,
) -> SkillFailure {
    match err {
        SpotifyError::Degraded { reason } => {
            warn!(target: "spotify", reason, "play_spotify failed: degraded");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_unauthorised",
                SPOTIFY_NOT_AUTHORISED,
            )
            .await
        }
        SpotifyError::NoResults { .. } => {
            let spoken = format!("I couldn't find anything for {} on Spotify.", query);
            speak_silent_failure_text(
                ctx,
                SkillFailureKind::UnknownEntity,
                "spotify_no_results",
                &spoken,
            )
            .await
        }
        SpotifyError::DeviceNotFound { .. } => {
            // Deliberate non-reclaim site: this arm is reached from a
            // `play_context` 404 (the device was just enumerated, then a play
            // call 404'd) — NOT the lookup-miss takeover case, which is
            // reclaimed+retried at the `Ok(None)` device-lookup branch in
            // `resolve_and_play`. Reclaiming here would risk a
            // reclaim→retry→404 loop; speak the terminal offline error. See the
            // scope note at the play_context call site.
            speak_silent_failure(
                ctx,
                SkillFailureKind::ResolveFailed,
                "spotify_device_not_found",
                SPOTIFY_SPEAKER_OFFLINE,
            )
            .await
        }
        SpotifyError::Unreachable(reason) => {
            warn!(target: "spotify", reason, "play_spotify failed: unreachable");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_unreachable",
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::TransferFailed { status, body } => {
            // Terminal arm — a user-initiated play routes TransferFailed
            // through drift recovery first (`recover_drifted_play`); this is
            // reached when recovery is unavailable or from non-recovering
            // callers. Same spoken error as `Unreachable` (its pre-split home).
            warn!(target: "spotify", status, body, "play_spotify failed: transfer 5xx");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_unreachable",
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::Rejected { status, body } => {
            warn!(target: "spotify", status, body, "play_spotify failed: 4xx");
            speak_silent_failure(
                ctx,
                SkillFailureKind::Internal,
                "spotify_play_failed",
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::Validation(message) => {
            SkillFailure::new(SkillFailureKind::Validation, message).with_tool("play_spotify")
        }
        SpotifyError::NoActiveSession => {
            speak_silent_failure(
                ctx,
                SkillFailureKind::ResolveFailed,
                "spotify_no_active_session",
                SPOTIFY_SPEAKER_OFFLINE,
            )
            .await
        }
    }
}

async fn speak_silent_failure(
    ctx: &OrchestratorContext,
    kind: SkillFailureKind,
    diagnostic: &'static str,
    spoken_text: &'static str,
) -> SkillFailure {
    speak_silent_failure_text(ctx, kind, diagnostic, spoken_text).await
}

async fn speak_silent_failure_text(
    ctx: &OrchestratorContext,
    kind: SkillFailureKind,
    diagnostic: &str,
    spoken_text: &str,
) -> SkillFailure {
    let mut failure = SkillFailure::new(kind, diagnostic).with_tool("play_spotify");
    if let Some(diag) = speak_error(&ctx.state, spoken_text).await {
        if let Ok(value) = serde_json::to_value(&diag) {
            failure = failure.with_existing_error_tts(value);
        }
    }
    failure.silent()
}

const SPOTIFY_NOT_AUTHORISED: &str = "Sorry, Spotify isn't authorised right now.";
pub(crate) const SPOTIFY_SPEAKER_OFFLINE: &str = "The kitchen speaker isn't online for Spotify.";
const SPOTIFY_UNREACHABLE: &str = "Sorry, Spotify isn't reachable right now.";
const SPOTIFY_PROMPT_FOR_TARGET: &str = "What would you like to play on Spotify?";
/// F10 bare-play resume confirmation — deliberately generic (not
/// track/context-specific) since music is the primary ack; this is a short
/// spoken cue that something is about to start.
const SPOTIFY_RESUME_CONFIRMATION: &str = "Resuming Spotify.";
/// Episode selector resolved no playable episode (out-of-range ordinal,
/// nothing playing for a relative step, or no episode on/before a date).
const SPOTIFY_EPISODE_NOT_FOUND: &str = "I couldn't find that episode.";
/// Date selection on a show whose episodes only report month/year
/// precision — we can't honour a by-day request.
const SPOTIFY_EPISODE_COARSE_PRECISION: &str = "I can't pick an episode by day for that show.";

/// Pull every structured field out of the parsed tool call into a
/// [`StructuredQuery`]. Empty/missing fields stay `None`. Empty cases
/// (no field set, no freeform query) are caught at the handler
/// boundary (per D7's "say what to play" branch).
pub fn extract_structured_query(tool_call: &ToolCall) -> StructuredQuery {
    let pick = |name: &str| -> Option<String> {
        tool_call
            .arguments
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    StructuredQuery {
        track: pick("track"),
        album: pick("album"),
        artist: pick("artist"),
        playlist: pick("playlist"),
        show: pick("show"),
        genre: pick("genre"),
        year: pick("year"),
        episode: pick("episode"),
        query: pick("query"),
    }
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

/// Smoke-checks that don't need an Ollama mock: claim regex, tool list
/// shape, scoped prompt boundaries, query extraction. The actual LLM
/// call is covered by the broader fixture / E2E suite.
#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_common::skill_prompts::play_spotify_schema;
    use serde_json::json;

    #[test]
    fn claim_matches_representative_utterances() {
        let yes = [
            // Original `spotify` keyword.
            "play Charli XCX on Spotify",
            "Hey Jarvis play Charli XCX on Spotify",
            "play a-ha on Spotify",
            "play The Weeknd on Spotify",
            "play Daily Mix 1 on Spotify",
            "play the playlist called Daily Mix 2 on Spotify",
            "Hey Jarvis, play Spotify",
            "SPOTIFY",
            "spotify some jazz please",
            // Extended music-account keywords: BBC voice surface
            // effectively never uses these nouns, so claiming Spotify
            // when the user says "album / track / artist / playlist"
            // gives Spotify routing without the literal `spotify` word.
            "play that album",
            "play the new Charli XCX album",
            "play a Charli XCX track",
            "play that track from earlier",
            "play me some Charli XCX as an artist",
            "play my Daily Mix 1 playlist",
            "ALBUM",
            "PLAYLIST",
            // The four family phrasings (per
            // `spotify-explicit-type-markers`). The fourth omits the
            // word 'spotify' entirely — it claims on the `track` keyword.
            "Hey jarvis play the Sam's Town Album on Spotify",
            "play Mr Brightside by the Killers on Spotify",
            "play the 'best of the Killers' playlist on Spotify",
            "play the track Wet Dream by Wet Leg",
            // Podcast keyword (task 3.1). `\bpodcast\b` claims Spotify
            // so utterances like "play the podcast Hard Fork" don't need
            // the literal word "spotify".
            "play the podcast Hard Fork",
            "play the Hard Fork podcast",
            "play Pivot podcast on Spotify",
        ];
        for u in yes {
            assert!(claim_regex_matches(u), "should claim: {u}");
        }
    }

    #[test]
    fn claim_does_not_match_non_spotify_utterances() {
        let no = [
            "play Radio 4",
            "play some music",
            "pause",
            "what's playing",
            "play The Archers",
            // Substrings within other words must not trigger
            // (`\b` is word-bounded).
            "spotifying", // not a real word, but proves \b semantics
            "play spotifyx",
            // Extended-keyword negatives: \b prevents substring matches.
            "tracking down",  // "track" inside "tracking" — no \b break
            "soundtrack",     // "track" inside "soundtrack" — no \b break
            "artistic",       // "artist" inside "artistic" — no \b break
            "albumin levels", // "album" inside "albumin" — no \b break
            // `show` and `episode` are intentionally absent from the
            // claim regex (D2: `show` false-matches imperatives;
            // `episode` has no useful surface yet).
            "show me the weather",
            "show me the news",
            "a new episode aired",
            // `\b` only fires between a word char and a non-word char;
            // in "podcaster" both `t` and `e` are word chars, so
            // `\bpodcast\b` doesn't match. Substring guard for the new
            // keyword.
            "podcaster",
        ];
        for u in no {
            assert!(!claim_regex_matches(u), "should NOT claim: {u}");
        }
    }

    #[test]
    fn claim_known_collision_play_the_track() {
        // Documented known-collision: an utterance like "play The Track"
        // (e.g. a hypothetical BBC programme named "The Track") WILL be
        // mis-claimed by Spotify today because the regex matches `\btrack\b`
        // anywhere. This is the deliberate trade-off recorded in
        // `project_spotify_disambiguation` and the design.md for
        // `spotify-explicit-type-markers` — the family's BBC vocabulary
        // doesn't collide today, so we accept the mis-claim risk in
        // exchange for not requiring "spotify" in every utterance.
        // When `activations` shows real mis-routes, revisit the regex.
        assert!(
            claim_regex_matches("play The Track"),
            "regression: regex no longer mis-claims 'play The Track' — revisit \
             the explicit-marker trade-off (see project_spotify_disambiguation)"
        );
    }

    #[test]
    fn tool_subset_contributes_play_spotify_to_aggregator() {
        // SpotifySkill contributes `play_spotify` to the aggregator
        // union as an ASR-degraded safety net (see
        // `feedback_add_play_spotify_to_aggregator`).
        let client = build_offline_client();
        let provider = Arc::new(RwLock::new(Provider::Bbc));
        let skill = SpotifySkill::new(client, provider);
        let tools = skill.tool_subset();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
            })
            .collect();
        assert_eq!(names, vec!["play_spotify"]);
    }

    #[test]
    fn system_prompt_fragment_describes_play_spotify() {
        let client = build_offline_client();
        let provider = Arc::new(RwLock::new(Provider::Bbc));
        let skill = SpotifySkill::new(client, provider);
        let frag = skill.system_prompt_fragment().expect("fragment");
        assert!(frag.contains("play_spotify"));
    }

    #[test]
    fn scoped_prompt_excludes_cross_skill_rule_names() {
        // The scoped prompt MUST NOT mention rule names for tools that
        // are not in its tool list. If the orchestrator ever copies a
        // chunk of `default_intent_prompt` into this string by accident,
        // it'd reintroduce cross-skill cross-talk on the scoped call.
        let forbidden = [
            "playback_control",
            "start_timer",
            "cancel_timer",
            "stop_everything",
            "add_to_shopping_list",
            "weather_query",
            "now_playing",
            "play_live_radio",
            "play_audio",
            "search_bbc_sounds",
        ];
        for name in forbidden {
            assert!(
                !SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(name),
                "scoped prompt leaks cross-skill rule name: {name}"
            );
        }
    }

    #[test]
    fn scoped_tool_list_is_exactly_play_spotify() {
        let tools = spotify_tools();
        assert_eq!(tools.len(), 1);
        let name = tools[0]
            .get("function")
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str);
        assert_eq!(name, Some("play_spotify"));
    }

    #[test]
    fn play_spotify_schema_required_fields() {
        // Only `heard_text` is required. `query` and the structured
        // fields (`track`, `album`, `artist`, `playlist`, `genre`,
        // `year`) are all optional — structured fields can substitute
        // for `query`.
        let schema = play_spotify_schema();
        let required = schema
            .get("function")
            .and_then(|f| f.get("parameters"))
            .and_then(|p| p.get("required"))
            .and_then(Value::as_array)
            .cloned()
            .expect("required array");
        let names: Vec<&str> = required.iter().filter_map(Value::as_str).collect();
        assert_eq!(
            names,
            vec!["heard_text"],
            "only heard_text must be required"
        );

        let properties = schema
            .get("function")
            .and_then(|f| f.get("parameters"))
            .and_then(|p| p.get("properties"))
            .and_then(Value::as_object)
            .expect("properties object");
        for field in [
            "track",
            "album",
            "artist",
            "playlist",
            "show",
            "genre",
            "year",
            "episode",
            "query",
            "heard_text",
        ] {
            assert!(
                properties.contains_key(field),
                "schema missing property {field}"
            );
        }
    }

    #[test]
    fn scoped_prompt_mentions_each_structured_field() {
        // The scoped prompt must name every structured field so the LLM
        // knows the slot exists. Drift between schema and prompt is a
        // class of bug we want a unit test to catch. `show` is the
        // podcast field added in `add-spotify-podcasts`.
        for field in [
            "track", "album", "artist", "playlist", "show", "genre", "year", "episode",
        ] {
            assert!(
                SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(field),
                "scoped prompt missing structured field: {field}"
            );
        }
    }

    #[test]
    fn scoped_prompt_and_fragment_carry_episode_selector_rule() {
        // Task 5.3: the `episode` selector rule must appear in BOTH the
        // scoped prompt and the aggregator-path fragment so the regex-claim
        // and ASR-degraded paths extract the selector identically. Assert
        // on the rule label and its verbatim-strip instruction, not just an
        // example, so dropping the rule trips the test.
        for prompt in [SPOTIFY_SCOPED_SYSTEM_PROMPT, SPOTIFY_PROMPT_FRAGMENT] {
            assert!(
                prompt.contains("Episode selector"),
                "prompt missing the episode-selector rule label"
            );
            assert!(
                prompt.contains("VERBATIM"),
                "prompt missing the verbatim selector-token instruction"
            );
        }
    }

    #[test]
    fn scoped_prompt_mentions_explicit_marker_rule() {
        // Per `spotify-explicit-type-markers` and `add-spotify-podcasts`:
        // the scoped prompt must teach the LLM to honour explicit type
        // markers ("the track X", "the album X", "the playlist X",
        // "the podcast X") as deterministic field selectors.
        for needle in ["the track", "the album", "the playlist", "the podcast"] {
            assert!(
                SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(needle),
                "scoped prompt missing explicit-marker rule needle: {needle:?}"
            );
        }
    }

    #[test]
    fn prompt_fragment_mentions_explicit_marker_rule() {
        // Same rule must be mirrored on the aggregator-path fragment so
        // ASR-degraded turns get identical routing (per design D5).
        // `show` / `"the podcast"` added for `add-spotify-podcasts`.
        for needle in ["the track", "the album", "the playlist", "the podcast"] {
            assert!(
                SPOTIFY_PROMPT_FRAGMENT.contains(needle),
                "SPOTIFY_PROMPT_FRAGMENT missing explicit-marker rule needle: {needle:?}"
            );
        }
    }

    #[test]
    fn scoped_prompt_strips_show_recency_filler() {
        // Per `add-spotify-podcast-latest` task 5.1: the scoped prompt must
        // teach the LLM to strip recency filler ("latest", "newest", "the")
        // from the `show` field so "play the latest Hard Fork podcast"
        // → show='hard fork', NOT show='latest hard fork'. Assert on the
        // strip *instruction* (not just the example words) so a future edit
        // that drops the rule but keeps an example trips the test.
        assert!(
            SPOTIFY_SCOPED_SYSTEM_PROMPT.contains("strip leading recency filler"),
            "scoped prompt missing the show filler-strip instruction"
        );
        for needle in ["latest", "newest", "the"] {
            assert!(
                SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(needle),
                "scoped prompt missing show filler-strip needle: {needle:?}"
            );
        }
    }

    #[test]
    fn prompt_fragment_strips_show_recency_filler() {
        // Parity with `scoped_prompt_strips_show_recency_filler`: the
        // aggregator-path fragment must carry the same show filler-strip
        // rule so ASR-degraded turns get identical extraction.
        assert!(
            SPOTIFY_PROMPT_FRAGMENT.contains("strip leading recency filler"),
            "SPOTIFY_PROMPT_FRAGMENT missing the show filler-strip instruction"
        );
        for needle in ["latest", "newest", "the"] {
            assert!(
                SPOTIFY_PROMPT_FRAGMENT.contains(needle),
                "SPOTIFY_PROMPT_FRAGMENT missing show filler-strip needle: {needle:?}"
            );
        }
    }

    #[test]
    fn extract_structured_query_freeform_only() {
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"query": "Charli XCX", "heard_text": "play charli xcx on spotify"}),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert_eq!(q.query.as_deref(), Some("Charli XCX"));
        assert_eq!(q.track, None);
        assert_eq!(q.album, None);
        assert_eq!(q.artist, None);
    }

    #[test]
    fn extract_structured_query_track_and_artist() {
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({
                "track": "running up that hill",
                "artist": "placebo",
                "heard_text": "play running up that hill by placebo on spotify",
            }),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert_eq!(q.track.as_deref(), Some("running up that hill"));
        assert_eq!(q.artist.as_deref(), Some("placebo"));
        assert_eq!(q.query, None);
    }

    #[test]
    fn extract_structured_query_missing_fields_are_none() {
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"heard_text": "play spotify"}),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert!(q.is_empty());
    }

    #[test]
    fn extract_structured_query_explicit_track_marker() {
        // Contract: when the LLM honours the explicit-marker rule for
        // "play the track Wet Dream by Wet Leg", it emits track + artist
        // with the marker noun ('track') stripped. This test does NOT
        // exercise the LLM — it pins the orchestrator's read of the
        // tool-call arguments so the post-LLM path is unambiguous.
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({
                "track": "Wet Dream",
                "artist": "Wet Leg",
                "heard_text": "play the track Wet Dream by Wet Leg",
            }),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert_eq!(q.track.as_deref(), Some("Wet Dream"));
        assert_eq!(q.artist.as_deref(), Some("Wet Leg"));
        assert_eq!(q.album, None);
        assert_eq!(q.playlist, None);
        assert_eq!(q.query, None);
    }

    #[test]
    fn extract_structured_query_show_field() {
        // Contract: when the LLM honours the explicit podcast-marker rule
        // (e.g. "play the podcast Hard Fork" → show='Hard Fork'), the
        // orchestrator reads the `show` field correctly. This pins the
        // post-LLM read so the `add-spotify-podcasts` path is unambiguous.
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({
                "show": "Hard Fork",
                "heard_text": "play the podcast Hard Fork",
            }),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert_eq!(q.show.as_deref(), Some("Hard Fork"));
        assert_eq!(q.track, None);
        assert_eq!(q.album, None);
        assert_eq!(q.artist, None);
        assert_eq!(q.playlist, None);
        assert_eq!(q.query, None);
        assert!(!q.is_empty(), "show field must make query non-empty");
    }

    #[test]
    fn extract_structured_query_show_and_episode_selector() {
        // Contract: "play the previous Hard Fork" → show + episode='previous'.
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({
                "show": "Hard Fork",
                "episode": "previous",
                "heard_text": "play the previous Hard Fork",
            }),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert_eq!(q.show.as_deref(), Some("Hard Fork"));
        assert_eq!(q.episode.as_deref(), Some("previous"));
    }

    #[test]
    fn extract_structured_query_episode_alone_is_empty() {
        // `episode` is a selector, not a play target: with no show/target
        // the query is still empty (handler prompts "what to play").
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({
                "episode": "previous",
                "heard_text": "play the previous one",
            }),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert_eq!(q.episode.as_deref(), Some("previous"));
        assert!(
            q.is_empty(),
            "episode selector alone must not satisfy is_empty"
        );
    }

    #[test]
    fn extract_structured_query_empty_strings_become_none() {
        // Empty strings are treated as missing — the handler's
        // is_empty() check catches the "say what to play" case.
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"query": "", "track": "", "heard_text": "hey jarvis play spotify"}),
            ..Default::default()
        };
        let q = extract_structured_query(&call);
        assert_eq!(q.query, None);
        assert_eq!(q.track, None);
        assert!(q.is_empty());
    }

    /// Build a SpotifyClient suitable for prompt/tool shape-checks. The
    /// client is permanently degraded — these tests inspect static
    /// prompt fragments and tool schemas that never touch the client.
    fn build_offline_client() -> Arc<SpotifyClient> {
        Arc::new(SpotifyClient::degraded_for_test())
    }
}
