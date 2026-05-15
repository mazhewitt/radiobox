//! Spotify skill — regex-claim on `\bspotify\b`, scoped LLM dispatch
//! against the warm gemma4:e4b chat surface with `tools=[play_spotify]`,
//! and a tool handler that searches Spotify, transfers to librespot,
//! and flips `current_provider = Spotify`.
//!
//! Routing shape (per `openspec/changes/add-spotify-playback/specs/
//! skill-routing/spec.md`):
//! - SpotifySkill is registered in `skill_list` so its `claim` runs in
//!   the first phase of the router.
//! - It is NOT in the picker-advertised set (`scoped_skills` in
//!   `server.rs`).
//! - It is NOT in `build_llm_aggregate` — the aggregator tool union
//!   does NOT include `play_spotify`. Audio-only / picker-failure
//!   paths cannot reach Spotify by design.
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
use radiobox_common::skill_prompts::spotify_tools;
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillOutcome, Utterance,
};
use radiobox_voice::{tools::ToolCall, Input, VoiceConfig};
use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tracing::warn;

use super::OrchestratorContext;
use crate::confirmation::speak_error;
use crate::spotify::{Provider, SearchOutcome, SearchResult, SpotifyClient, SpotifyError};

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
You are the Spotify intent parser for a household kitchen voice assistant. The user wants to play music from their Spotify account. Emit exactly one tool call to `play_spotify(query, heard_text)`.

- `query` is the search text Spotify will run. Extract the artist, album, playlist, or genre the user named. Strip the word 'spotify' and any 'on spotify' suffix. Strip filler words like 'please', 'for me', 'would you', 'I want to'. Strip 'play' / 'put on' verbs.
- If the user named an album or playlist by name (e.g. 'Daily Mix 1', 'Release Radar'), pass that name through verbatim — Spotify's search will find it.
- If the user named an artist (e.g. 'Charli XCX', 'a-ha', 'The Weeknd'), pass the artist name through.
- If the user named a genre or mood (e.g. 'some jazz', 'something upbeat'), pass that through as the query.
- `query` MUST NOT be empty. If the user said only the word 'spotify' with no extractable target, still emit `play_spotify` but set `query` to an empty string — the orchestrator handles the prompt-for-target case.
- Do not respond with prose — call the tool.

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
/// Trade-off: if BBC ever introduces a programme whose name contains
/// one of these words (e.g. "The Album Show"), it'd be mis-claimed.
/// Today the household's BBC vocabulary doesn't collide; revisit if
/// `activations` shows real mis-routes.
static SPOTIFY_CLAIM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(spotify|album|track|artist|playlist)\b")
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

#[async_trait]
impl Skill<OrchestratorContext> for SpotifySkill {
    fn id(&self) -> &'static str {
        "spotify"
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
    async fn claim(
        &self,
        _ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Claim> {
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

        // Fast-path regex: catch the canonical "play X on spotify"
        // shape and skip the scoped LLM call entirely. Saves ~5s warm
        // / 28s cold (Ollama model reload). Mirrors the BBC live-
        // station regex fast path. Anything the regex doesn't catch
        // falls through to the LLM below.
        if let Some(query) = extract_query_fast_path(&utt.text) {
            tracing::info!(
                target: "spotify",
                query = %query,
                "play_spotify fast-path regex matched, skipping LLM",
            );
            return self
                .play_spotify_handler(ctx, &query, utt.text.trim())
                .await;
        }

        // Scoped LLM call: `tools=[play_spotify]` only.
        let text = (!utt.text.trim().is_empty()).then(|| utt.text.clone());
        let input = Input {
            text,
            audio: utt.audio.clone(),
        };
        let cfg = VoiceConfig::default();
        let scoped_tools = spotify_tools();
        let tool_call = match ollama::chat_with_text_fallback(
            &input,
            &cfg,
            SPOTIFY_SCOPED_SYSTEM_PROMPT,
            &scoped_tools,
        )
        .await
        {
            Ok(c) => c,
            Err(err) => {
                let kind = classify_voice_error(&err);
                return Err(SkillFailure::new(kind, err.to_string()).with_tool("play_spotify"));
            }
        };

        if tool_call.name != "play_spotify" {
            // LLM returned a different tool name — silent (D7).
            return Err(
                SkillFailure::new(SkillFailureKind::Internal, format!(
                    "spotify scoped dispatch returned non-spotify tool: {}",
                    tool_call.name
                ))
                .silent()
                .with_tool("play_spotify"),
            );
        }

        let query = extract_query(&tool_call).unwrap_or_default();
        let heard_text = tool_call
            .arguments
            .get("heard_text")
            .and_then(Value::as_str)
            .unwrap_or(&utt.text)
            .to_string();

        self.play_spotify_handler(ctx, &query, &heard_text).await
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        // SpotifySkill is NOT included in the aggregator (per
        // skill-routing delta). Returning `None` keeps it out by
        // construction even if it ever leaked into `build_llm_aggregate`.
        None
    }

    fn tool_subset(&self) -> Vec<Value> {
        // Same rationale: empty so a stray inclusion still wouldn't
        // surface `play_spotify` in the aggregator's tool union.
        Vec::new()
    }
}

impl SpotifySkill {
    /// `play_spotify` tool handler — invoked once the LLM picked the
    /// tool. Validates query, searches Spotify, looks up the librespot
    /// device, transfers + plays the context, and flips
    /// `current_provider = Spotify` on success.
    pub async fn play_spotify_handler(
        &self,
        ctx: &OrchestratorContext,
        query: &str,
        heard_text: &str,
    ) -> Result<SkillOutcome, SkillFailure> {
        let q = query.trim();
        if q.is_empty() {
            // LLM gave us "spotify" with no extractable target —
            // prompt for one rather than silently failing (D7).
            return Err(self
                .speak_and_silent_failure(
                    ctx,
                    SkillFailureKind::Validation,
                    "validation",
                    SPOTIFY_PROMPT_FOR_TARGET,
                )
                .await);
        }

        // 1. Search across all types in one call. The client applies
        //    an artist-exact-match shortcut; if that doesn't fire we
        //    get back candidate playlists + albums for the LLM to
        //    rerank with the user's actual phrasing for context.
        let outcome = match self.spotify.search(q).await {
            Ok(o) => o,
            Err(err) => return Err(self.map_spotify_error(ctx, err, q).await),
        };
        let search = match outcome {
            SearchOutcome::Artist(r) => r,
            SearchOutcome::Empty => {
                return Err(self
                    .map_spotify_error(
                        ctx,
                        SpotifyError::NoResults {
                            query: q.to_string(),
                        },
                        q,
                    )
                    .await);
            }
            SearchOutcome::Candidates { playlists, albums } => {
                match self
                    .rerank_with_llm(ctx, q, heard_text, &playlists, &albums)
                    .await
                {
                    Ok(r) => r,
                    Err(err) => return Err(err),
                }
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
            Err(err) => return Err(self.map_spotify_error(ctx, err, q).await),
        };

        // 3. Transfer + play.
        if let Err(err) = self.spotify.play_context(&search.uri, &device).await {
            return Err(self.map_spotify_error(ctx, err, q).await);
        }

        // 4. Provider switch (D1).
        *self.current_provider.write().await = Provider::Spotify;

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
                "query": q,
                "context_type": context_type,
                "context_uri": search.uri,
                "context_name": search.name,
            }),
            should_unpause_after: false,
            attributed_skill: Some("spotify"),
        })
    }

    /// LLM-rerank the candidate playlists and albums against the
    /// user's original utterance. The artist-exact-match shortcut
    /// already fired before we got here, so the candidates are
    /// genuinely ambiguous (e.g. "play blur" returned both the "90s
    /// BritPop" playlist and the "Blur: The Best Of" album).
    ///
    /// Prompt: small, JSON-output, model = warm gemma4:e4b. We pass
    /// the user's `heard_text` (the actual utterance) so the LLM has
    /// the conversational context, not just the cleaned query — this
    /// helps it disambiguate things like "play me a sad playlist"
    /// (wants a playlist) vs "play parklife" (wants an album).
    ///
    /// On any LLM error we fall through to a deterministic default:
    /// top playlist if available, else top album. Never blocks
    /// playback on the rerank step alone.
    async fn rerank_with_llm(
        &self,
        ctx: &OrchestratorContext,
        query: &str,
        heard_text: &str,
        playlists: &[SearchResult],
        albums: &[SearchResult],
    ) -> Result<SearchResult, SkillFailure> {
        if playlists.is_empty() && albums.is_empty() {
            return Err(self
                .map_spotify_error(
                    ctx,
                    SpotifyError::NoResults {
                        query: query.to_string(),
                    },
                    query,
                )
                .await);
        }
        // Build the numbered candidate list. Index 1..N (humans
        // count from 1; easier for the LLM than 0-indexed).
        let mut numbered: Vec<&SearchResult> = Vec::new();
        let mut prompt_lines: Vec<String> = Vec::new();
        for sr in playlists.iter().chain(albums.iter()) {
            numbered.push(sr);
            let idx = numbered.len();
            prompt_lines.push(format!(
                "{idx}. {kind}: {name}",
                kind = sr.kind.as_str(),
                name = sr.name,
            ));
        }
        if numbered.len() == 1 {
            // Only one candidate — no rerank needed.
            return Ok(numbered[0].clone());
        }

        let prompt = format!(
            "User said: {heard_text:?}\n\
             Pick the best Spotify context to play. Reply with ONLY the index number (1, 2, 3, …).\n\n\
             Candidates:\n{}",
            prompt_lines.join("\n"),
        );

        let input = Input {
            text: Some(prompt.clone()),
            audio: None,
        };
        let cfg = VoiceConfig::default();
        match ollama::chat_with_text_fallback(
            &input,
            &cfg,
            "You are picking the best Spotify context for a household voice assistant. Reply with ONLY the index number; nothing else.",
            &[],
        )
        .await
        {
            Ok(_) => {
                // chat_with_text_fallback returns a ToolCall, but
                // we passed `tools=[]` so the model should be in
                // plain-text mode. The text mode returns NoToolCall
                // error with the raw text. Treat as fall-through.
                tracing::warn!(target: "spotify", "rerank unexpectedly returned a tool call");
                Ok(numbered[0].clone())
            }
            Err(err) => {
                // The plain-text response comes back as a
                // `VoiceError::NoToolCall { raw }`. Parse the raw
                // text for the index.
                if let Some(idx) = parse_rerank_index(&err.to_string(), numbered.len()) {
                    tracing::info!(
                        target: "spotify",
                        idx,
                        kind = numbered[idx - 1].kind.as_str(),
                        name = %numbered[idx - 1].name,
                        "rerank LLM picked candidate",
                    );
                    return Ok(numbered[idx - 1].clone());
                }
                tracing::warn!(
                    target: "spotify",
                    error = %err,
                    "rerank LLM failed; falling back to top playlist / album",
                );
                Ok(numbered[0].clone())
            }
        }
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

const SPOTIFY_NOT_AUTHORISED: &str = "Sorry, Spotify isn't authorised right now.";
const SPOTIFY_SPEAKER_OFFLINE: &str = "The kitchen speaker isn't online for Spotify.";
const SPOTIFY_UNREACHABLE: &str = "Sorry, Spotify isn't reachable right now.";
const SPOTIFY_PROMPT_FOR_TARGET: &str = "What would you like to play on Spotify?";

/// Pull the `query` argument out of the parsed tool call. Spotify's
/// query handling is permissive — empty strings are caught at the
/// handler boundary (per D7's "say what to play" branch).
pub fn extract_query(tool_call: &ToolCall) -> Option<String> {
    tool_call
        .arguments
        .get("query")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
}

/// Fast-path query extraction: pull "X" out of "play X on spotify"
/// without bothering the scoped LLM. Returns `Some(X)` when the
/// utterance matches the canonical shape; `None` otherwise (caller
/// falls back to the LLM, which handles complex phrasings like
/// "put on a Charli XCX album" or "stick on Daily Mix 1 on Spotify").
///
/// Latency win: ~5s warm / ~28s cold-Ollama → ~200ms (just the
/// downstream Spotify search + transfer + play). Mirrors the BBC
/// live-station regex fast path's spirit.
///
/// Not end-anchored: utterances can carry trailing garbage from the
/// audio capture (e.g. UTM 2026-05-15: ASR captured both the user's
/// command AND librespot's previous output → "play blur on spotify
/// Plays. Oasis!"). Non-greedy `(.+?)` stops at the FIRST occurrence
/// of " on spotify", so the captured query is whatever the user said
/// before the suffix — anything after is ignored.
pub fn extract_query_fast_path(text: &str) -> Option<String> {
    static FAST_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
        // (?i) case-insensitive
        // (?:^|\b)              start or word boundary (handles
        //                       leading whitespace and lets the verb
        //                       sit after a stripped wake phrase)
        // (?:play|put on|put|hear|listen to)\s+   verb
        // (.+?)                 query (non-greedy — stops at first
        //                       " on spotify" match)
        // \s+on\s+spotify\b     suffix anchored as a whole word
        Regex::new(r"(?i)(?:^|\b)(?:play|put\s+on|put|hear|listen\s+to)\s+(.+?)\s+on\s+spotify\b")
            .expect("compile spotify fast-path regex")
    });
    let captures = FAST_PATH_RE.captures(text.trim())?;
    let q = captures.get(1)?.as_str().trim();
    if q.is_empty() {
        return None;
    }
    Some(q.to_string())
}

/// Find the first 1..=max integer in `raw` and return it as a 1-based
/// index. Used to recover the LLM's rerank pick from a free-text
/// response like "1" or "I'd go with 2." or "The answer is 3".
/// Returns `None` if no in-range integer appears.
pub fn parse_rerank_index(raw: &str, max: usize) -> Option<usize> {
    let mut current: usize = 0;
    let mut have_digit = false;
    for c in raw.chars() {
        if let Some(d) = c.to_digit(10) {
            current = current.saturating_mul(10) + d as usize;
            have_digit = true;
        } else if have_digit {
            if current >= 1 && current <= max {
                return Some(current);
            }
            current = 0;
            have_digit = false;
        }
    }
    if have_digit && current >= 1 && current <= max {
        Some(current)
    } else {
        None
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
            "tracking down", // "track" inside "tracking" — no \b break
            "soundtrack",    // "track" inside "soundtrack" — no \b break
            "artistic",      // "artist" inside "artistic" — no \b break
            "albumin levels", // "album" inside "albumin" — no \b break
        ];
        for u in no {
            assert!(!claim_regex_matches(u), "should NOT claim: {u}");
        }
    }

    #[test]
    fn rerank_index_parser_picks_first_in_range() {
        // Plain integer.
        assert_eq!(parse_rerank_index("1", 3), Some(1));
        assert_eq!(parse_rerank_index("3", 3), Some(3));
        // Trailing prose.
        assert_eq!(parse_rerank_index("2.", 3), Some(2));
        assert_eq!(parse_rerank_index("I'd pick 2.", 3), Some(2));
        // Leading prose.
        assert_eq!(parse_rerank_index("The answer is 1", 3), Some(1));
        // Out of range falls through.
        assert_eq!(parse_rerank_index("7", 3), None);
        // Numbers in URLs / wrapping noise — first in-range wins.
        assert_eq!(
            parse_rerank_index("HTTP 200: candidate 2 looks right", 3),
            Some(2)
        );
        // No digits at all.
        assert_eq!(parse_rerank_index("none of these", 3), None);
    }

    #[test]
    fn fast_path_extracts_canonical_play_X_on_spotify() {
        let cases = [
            ("play Charli XCX on Spotify", "Charli XCX"),
            ("Play a-ha on Spotify", "a-ha"),
            ("play The Weeknd on Spotify", "The Weeknd"),
            ("play Daily Mix 1 on Spotify", "Daily Mix 1"),
            ("play release radar on spotify", "release radar"),
            (
                "play the playlist called Daily Mix 2 on Spotify",
                "the playlist called Daily Mix 2",
            ),
            // Trailing punctuation tolerated.
            ("Play Charli XCX on Spotify.", "Charli XCX"),
            ("play Charli XCX on Spotify!", "Charli XCX"),
            ("play Charli XCX on Spotify?", "Charli XCX"),
            // Trailing whitespace tolerated.
            ("play Charli XCX on Spotify ", "Charli XCX"),
            // Synonym verbs.
            ("put on Charli XCX on Spotify", "Charli XCX"),
            ("listen to Charli XCX on Spotify", "Charli XCX"),
            // Trailing garbage from ASR audio capture: UTM
            // 2026-05-15 transcribed both the user's command and
            // librespot's previous output in one frame as "play blur
            // on spotify Plays. Oasis!". Non-greedy match must stop
            // at the first "on spotify" and ignore the rest.
            ("play blur on spotify Plays. Oasis!", "blur"),
            ("play Charli XCX on Spotify and turn it up", "Charli XCX"),
        ];
        for (input, want) in cases {
            let got = extract_query_fast_path(input)
                .unwrap_or_else(|| panic!("fast-path missed: {input}"));
            assert_eq!(got, want, "for input {input:?}");
        }
    }

    #[test]
    fn fast_path_falls_through_for_non_canonical_phrasings() {
        // Anything that doesn't match the verb + "on spotify" shape
        // should return None and let the LLM handle it.
        let cases = [
            "Hey Jarvis, play Spotify",       // no extractable target
            "play that album",                // no "on spotify" suffix (album/track/etc. claim alone)
            "play a Charli XCX track",        // ditto
            "play Charli XCX",                // bare "play X" — BBC's territory by default
            "Spotify, play Charli XCX",       // wrong word order
            "what's playing on spotify",      // now_playing, not play
            "spotify",                        // bare keyword
        ];
        for input in cases {
            assert!(
                extract_query_fast_path(input).is_none(),
                "fast-path should not match {input:?}, got: {:?}",
                extract_query_fast_path(input)
            );
        }
    }

    #[test]
    fn tool_subset_is_empty() {
        // SpotifySkill must not contribute to the aggregator tool union
        // (per skill-routing spec).
        let client = build_offline_client();
        let provider = Arc::new(RwLock::new(Provider::Bbc));
        let skill = SpotifySkill::new(client, provider);
        assert!(skill.tool_subset().is_empty());
    }

    #[test]
    fn system_prompt_fragment_is_none() {
        // Same reason as tool_subset — keep the aggregator clean.
        let client = build_offline_client();
        let provider = Arc::new(RwLock::new(Provider::Bbc));
        let skill = SpotifySkill::new(client, provider);
        assert!(skill.system_prompt_fragment().is_none());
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
        let schema = play_spotify_schema();
        let required = schema
            .get("function")
            .and_then(|f| f.get("parameters"))
            .and_then(|p| p.get("required"))
            .and_then(Value::as_array)
            .cloned()
            .expect("required array");
        let names: Vec<&str> = required.iter().filter_map(Value::as_str).collect();
        assert!(names.contains(&"query"), "query must be required");
        assert!(names.contains(&"heard_text"), "heard_text must be required");
    }

    #[test]
    fn extract_query_returns_clean_query() {
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"query": "Charli XCX", "heard_text": "play charli xcx on spotify"}),
        };
        assert_eq!(extract_query(&call).as_deref(), Some("Charli XCX"));
    }

    #[test]
    fn extract_query_missing_returns_none() {
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"heard_text": "play spotify"}),
        };
        assert_eq!(extract_query(&call), None);
    }

    #[test]
    fn extract_query_empty_string_is_some_empty() {
        // The handler treats empty-string and missing the same way
        // (both flow into the "What would you like to play?" prompt).
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({"query": "", "heard_text": "hey jarvis play spotify"}),
        };
        assert_eq!(extract_query(&call).as_deref(), Some(""));
    }

    /// Build a SpotifyClient pointing at a non-existent token file —
    /// trivially degraded, enough for shape-checks.
    fn build_offline_client() -> Arc<SpotifyClient> {
        let tmp = std::env::temp_dir().join("nonexistent-spotify-token-for-tests.json");
        Arc::new(SpotifyClient::from_token_file(tmp))
    }
}
