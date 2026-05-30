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
//! - LLM emits `play_spotify` with empty query → spoken "What would
//!   you like to play?".

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use radiobox_common::skill_prompts::{spotify_tools, SPOTIFY_PROMPT_FRAGMENT};
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{tools::ToolCall, Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tracing::warn;
use uuid::Uuid;

use super::OrchestratorContext;
use crate::confirmation::speak_error;
use crate::spotify::{Provider, SearchOutcome, SpotifyClient, SpotifyError, StructuredQuery};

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
- If the utterance contains 'the podcast <X>' or '<X> podcast' or 'the <X> podcast', set `show=<X>`. The marker noun 'podcast' is stripped. There is no `by <Y>` clause for podcasts — pass any trailing clause (e.g. host name) through as part of the show name. Example: 'play the podcast Hard Fork' → show='Hard Fork'. 'play the Hard Fork podcast' → show='Hard Fork'. 'play Pivot podcast on Spotify' → show='Pivot'.
The marker noun itself ('track' / 'album' / 'playlist' / 'podcast') is stripped from every field value.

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
            return Err(self
                .speak_and_silent_failure(
                    ctx,
                    SkillFailureKind::Internal,
                    "spotify_unauthorised",
                    SPOTIFY_NOT_AUTHORISED,
                )
                .await);
        }

        // Scoped LLM call: `tools=[play_spotify]` only.
        let input = Input::text(utt.text.clone());
        let cfg = VoiceConfig::default();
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
        if q.is_empty() {
            // No structured field AND no freeform query — prompt for
            // a target rather than silently failing (D7).
            return Err(self
                .speak_and_silent_failure(
                    ctx,
                    SkillFailureKind::Validation,
                    "validation",
                    SPOTIFY_PROMPT_FOR_TARGET,
                )
                .await);
        }
        let label = q.display_label();

        // 1. Structured search. The builder serialises filled fields
        //    into Spotify's `q=field:"value"` syntax and selects
        //    `type=` to match the dominant field. resolve_outcome
        //    then picks per the cascade (track → album → playlist →
        //    fallback heuristic).
        let outcome = match self.spotify.search_structured(&q).await {
            Ok(o) => o,
            Err(err) => return Err(self.map_spotify_error(ctx, err, &label).await),
        };
        let search = match outcome {
            SearchOutcome::Pick(r) => r,
            SearchOutcome::Empty => {
                return Err(self
                    .map_spotify_error(
                        ctx,
                        SpotifyError::NoResults {
                            query: label.clone(),
                        },
                        &label,
                    )
                    .await);
            }
        };

        // 2. Device lookup by name (D2 — no cached id).
        let device = match self.spotify.lookup_device_by_name(DEVICE_NAME).await {
            Ok(Some(d)) => d,
            Ok(None) => {
                return Err(self
                    .speak_and_silent_failure(
                        ctx,
                        SkillFailureKind::ResolveFailed,
                        "spotify_device_not_found",
                        SPOTIFY_SPEAKER_OFFLINE,
                    )
                    .await);
            }
            Err(err) => return Err(self.map_spotify_error(ctx, err, &label).await),
        };

        // 3. Transfer + play. Pass `search.kind` so play_context picks
        //    the right body shape (uris=[...] for Track,
        //    context_uri=... for everything else).
        if let Err(err) = self
            .spotify
            .play_context(&search.uri, &search.kind, &device)
            .await
        {
            return Err(self.map_spotify_error(ctx, err, &label).await);
        }

        // 4. Provider switch (D1).
        *self.current_provider.write().await = Provider::Spotify;
        ctx.state
            .listen_window
            .note_provider_playing(Provider::Spotify)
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
            via: IntentVia::Llm,
            tool: Some("play_spotify".to_string()),
            result,
            // Music is the ack — no spoken confirmation (per design /
            // proposal).
            confirmation: None,
            activation_args: json!({
                "query": label,
                "context_type": context_type,
                "context_uri": search.uri,
                "context_name": search.name,
            }),
            attributed_skill: Some("spotify"),
        })
    }

    async fn map_spotify_error(
        &self,
        ctx: &OrchestratorContext,
        err: SpotifyError,
        query: &str,
    ) -> SkillFailure {
        match err {
            SpotifyError::Degraded { reason } => {
                warn!(target: "spotify", reason, "play_spotify failed: degraded");
                self.speak_and_silent_failure(
                    ctx,
                    SkillFailureKind::Internal,
                    "spotify_unauthorised",
                    SPOTIFY_NOT_AUTHORISED,
                )
                .await
            }
            SpotifyError::NoResults { .. } => {
                let spoken = format!("I couldn't find anything for {} on Spotify.", query);
                self.speak_and_silent_failure_text(
                    ctx,
                    SkillFailureKind::UnknownEntity,
                    "spotify_no_results",
                    &spoken,
                )
                .await
            }
            SpotifyError::DeviceNotFound { .. } => {
                self.speak_and_silent_failure(
                    ctx,
                    SkillFailureKind::ResolveFailed,
                    "spotify_device_not_found",
                    SPOTIFY_SPEAKER_OFFLINE,
                )
                .await
            }
            SpotifyError::Unreachable(reason) => {
                warn!(target: "spotify", reason, "play_spotify failed: unreachable");
                self.speak_and_silent_failure(
                    ctx,
                    SkillFailureKind::Internal,
                    "spotify_unreachable",
                    SPOTIFY_UNREACHABLE,
                )
                .await
            }
            SpotifyError::Rejected { status, body } => {
                warn!(target: "spotify", status, body, "play_spotify failed: 4xx");
                self.speak_and_silent_failure(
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
                self.speak_and_silent_failure(
                    ctx,
                    SkillFailureKind::ResolveFailed,
                    "spotify_no_active_session",
                    SPOTIFY_SPEAKER_OFFLINE,
                )
                .await
            }
        }
    }

    async fn speak_and_silent_failure(
        &self,
        ctx: &OrchestratorContext,
        kind: SkillFailureKind,
        diagnostic: &'static str,
        spoken_text: &'static str,
    ) -> SkillFailure {
        self.speak_and_silent_failure_text(ctx, kind, diagnostic, spoken_text)
            .await
    }

    async fn speak_and_silent_failure_text(
        &self,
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
            query,
        } => StructuredQuery {
            track: track.clone(),
            album: album.clone(),
            artist: artist.clone(),
            playlist: playlist.clone(),
            show: show.clone(),
            genre: genre.clone(),
            year: year.clone(),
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

    if q.is_empty() {
        return Err(speak_silent_failure(
            ctx,
            SkillFailureKind::Validation,
            "validation",
            SPOTIFY_PROMPT_FOR_TARGET,
        )
        .await);
    }
    let label = q.display_label();

    let outcome = match ctx.state.spotify_client.search_structured(&q).await {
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

    let device = match ctx
        .state
        .spotify_client
        .lookup_device_by_name(DEVICE_NAME)
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Err(speak_silent_failure(
                ctx,
                SkillFailureKind::ResolveFailed,
                "spotify_device_not_found",
                SPOTIFY_SPEAKER_OFFLINE,
            )
            .await);
        }
        Err(err) => return Err(map_spotify_error_ctx(ctx, err, &label).await),
    };

    if let Err(err) = ctx
        .state
        .spotify_client
        .play_context(&search.uri, &search.kind, &device)
        .await
    {
        return Err(map_spotify_error_ctx(ctx, err, &label).await);
    }

    *ctx.state.current_provider.write().await = Provider::Spotify;
    ctx.state
        .listen_window
        .note_provider_playing(Provider::Spotify)
        .await;

    let context_type = search.kind.as_str();
    let result = json!({
        "context_type": context_type,
        "context_uri": search.uri,
        "context_name": search.name,
        "device_name": DEVICE_NAME,
        "state": "playing",
        "heard_text": resolved.heard_text,
    });

    Ok(SkillOutcome {
        via,
        tool: Some("play_spotify".to_string()),
        result,
        confirmation: None,
        activation_args: json!({
            "query": label,
            "context_type": context_type,
            "context_uri": search.uri,
            "context_name": search.name,
        }),
        attributed_skill: Some("spotify"),
    })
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
const SPOTIFY_SPEAKER_OFFLINE: &str = "The kitchen speaker isn't online for Spotify.";
const SPOTIFY_UNREACHABLE: &str = "Sorry, Spotify isn't reachable right now.";
const SPOTIFY_PROMPT_FOR_TARGET: &str = "What would you like to play on Spotify?";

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
        for field in ["track", "album", "artist", "playlist", "show", "genre", "year"] {
            assert!(
                SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(field),
                "scoped prompt missing structured field: {field}"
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
    fn extract_structured_query_freeform_only() {
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"query": "Charli XCX", "heard_text": "play charli xcx on spotify"}),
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
    fn extract_structured_query_empty_strings_become_none() {
        // Empty strings are treated as missing — the handler's
        // is_empty() check catches the "say what to play" case.
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"query": "", "track": "", "heard_text": "hey jarvis play spotify"}),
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
