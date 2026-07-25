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

use std::sync::Arc;

use async_trait::async_trait;
use radiobox_common::skill_prompts::{spotify_tools, SPOTIFY_PROMPT_FRAGMENT};
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{Input, VoiceConfig};
use serde_json::Value;
use tokio::sync::RwLock;
use tracing::warn;
use uuid::Uuid;

use super::OrchestratorContext;
use crate::spotify::{Provider, SpotifyClient, StructuredQuery};

pub(crate) mod aggregator;
#[cfg(test)]
mod claim_tests;
#[cfg(test)]
mod prompt_tests;
pub(crate) mod episodes;
pub(crate) mod failure;
pub mod intent;
mod play;
pub(crate) mod recovery;
mod resume;

use failure::{classify_voice_error, speak_silent_failure, SPOTIFY_NOT_AUTHORISED};
use intent::{claim_regex_matches, extract_structured_query, SPOTIFY_SCOPED_SYSTEM_PROMPT};
use play::resolve_and_play;

/// Device name we tell librespot to advertise; matched against
/// `/v1/me/player/devices` on every play (per design D2).
const DEVICE_NAME: &str = "Radiobox";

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

/// Smoke-checks that don't need an Ollama mock: claim regex, tool list
/// shape, scoped prompt boundaries, query extraction. The actual LLM
/// call is covered by the broader fixture / E2E suite.
#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_voice::tools::ToolCall;
    use serde_json::json;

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
}
