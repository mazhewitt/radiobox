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
//!   uses [`aggregator::dispatch_play_spotify`] (a free function that goes
//!   through `ctx.state.spotify_client` directly, bypassing the
//!   `SpotifySkill` instance).
//!
//! Failure mapping (per `add-spotify-playback/design.md` D7):
//! - degraded → "Sorry, Spotify isn't authorised right now."
//! - zero search results → "I couldn't find anything for <query>."
//! - device not found (librespot offline) → "The kitchen speaker isn't
//!   online for Spotify."
//! - 5xx / unreachable → "Sorry, Spotify isn't reachable right now."
//! - a request Spotify answered and refused (4xx, or a 403 after which
//!   nothing started) → "Sorry, Spotify wouldn't play that."
//! - LLM emits no tool call OR a non-`play_spotify` tool call → silent.
//! - LLM emits `play_spotify` with an empty structured query AND no
//!   freeform query (bare "play spotify") → F10
//!   (`.scratch/archive/voice-reliability/05-spotify-entity-and-bare-play.md`):
//!   resume the last/active Spotify session if one exists (same
//!   warm-resume / cold-replay client calls as provider-named "resume
//!   Spotify"); with nothing to resume, open a spoken clarify follow-up
//!   ("What would you like to play on Spotify?") — a successful turn,
//!   NOT a validation failure.

use std::sync::Arc;

use async_trait::async_trait;
use radiobox_common::skill_prompts::{spotify_tools, SPOTIFY_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::tools::ToolCall;
use serde_json::Value;
use tracing::warn;

use super::scoped_extract::{classify_voice_error, scoped_extract_tool_call};
use super::OrchestratorContext;
use crate::playback_memory::PlaybackMemory;
use crate::spotify::{SpotifyClient, StructuredQuery};

pub(crate) mod aggregator;
#[cfg(test)]
mod claim_tests;
pub(crate) mod episodes;
pub(crate) mod failure;
pub mod intent;
mod play;
#[cfg(test)]
mod prompt_tests;
#[cfg(test)]
mod query_tests;
pub(crate) mod recovery;
mod resume;

use failure::{speak_silent_failure, SPOTIFY_NOT_AUTHORISED};
use intent::{claim_regex_matches, extract_structured_query, SPOTIFY_SCOPED_SYSTEM_PROMPT};
use play::resolve_and_play;

/// Device name we tell librespot to advertise; matched against
/// `/v1/me/player/devices` on every play (per design D2).
const DEVICE_NAME: &str = "Radiobox";

pub struct SpotifySkill {
    spotify: Arc<SpotifyClient>,
    playback: Arc<PlaybackMemory>,
}

impl SpotifySkill {
    pub fn new(spotify: Arc<SpotifyClient>, playback: Arc<PlaybackMemory>) -> Self {
        Self { spotify, playback }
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
                SkillFailureKind::SpotifyUnauthorised,
                "spotify_unauthorised",
                SPOTIFY_NOT_AUTHORISED,
            )
            .await);
        }

        // Scoped LLM call: `tools=[play_spotify]` only. The raw-tool-call
        // entry point — spotify reads the `ToolCall` itself (see
        // `spotify_tool_call_to_dispatch_args`), so no command/resolve.
        let scoped_tools = spotify_tools();
        let chat_result = scoped_extract_tool_call(
            self.id(),
            SPOTIFY_SCOPED_SYSTEM_PROMPT,
            &scoped_tools,
            &utt.text,
        )
        .await;
        let tool_call = match chat_result {
            Ok(c) => c,
            Err(err) => {
                let kind = classify_voice_error(&err);
                return Err(SkillFailure::new(kind, err.to_string()).with_tool("play_spotify"));
            }
        };

        let (q, heard_text) = spotify_tool_call_to_dispatch_args(&tool_call, &utt.text)?;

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
            &self.playback,
            q,
            heard_text,
            IntentVia::Llm,
        )
        .await
    }
}

/// The post-chat POLICY of spotify's scoped dispatch, kept out of the
/// shared `scoped_extract_tool_call` helper because both halves of it
/// diverge from every other scoped skill (issue
/// `.scratch/archive/architecture-debt-survey/03-scoped-skill-call-boilerplate.md`,
/// iterations 4–5):
///
/// - a tool name that is NOT `play_spotify` is a SILENT `Internal` (D7 of
///   `add-spotify-playback`), where the shared command/resolve path would
///   raise a spoken `UnknownTool`;
/// - `heard_text` falls back to the utterance when the model omits it
///   (the tool schema marks it required, so the shared path would turn a
///   still-playable turn into a hard failure — real, given gemma-nvfp4's
///   field-dropping history).
fn spotify_tool_call_to_dispatch_args(
    tool_call: &ToolCall,
    utt_text: &str,
) -> Result<(StructuredQuery, String), SkillFailure> {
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

    let q = extract_structured_query(tool_call);
    let heard_text = tool_call
        .arguments
        .get("heard_text")
        .and_then(Value::as_str)
        .unwrap_or(utt_text)
        .to_string();

    Ok((q, heard_text))
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;
    use crate::server::ServerState;
    use tempfile::TempDir;

    /// A non-degraded `SpotifySkill` + context. No mock servers: the
    /// scoped LLM call fails first, so Spotify itself is never reached —
    /// all this needs is a token file that parses, so `is_degraded()`
    /// returns `None` and `dispatch` does NOT take the auth fast-fail.
    fn skill_and_ctx(dir: &TempDir) -> (SpotifySkill, OrchestratorContext) {
        let token_path = dir.path().join("spotify-token.json");
        std::fs::write(
            &token_path,
            serde_json::to_string(&serde_json::json!({
                "refresh_token": "RT",
                "client_id": "test_client_id",
                "obtained_at": 0u64,
                "scopes": "user-modify-playback-state",
            }))
            .unwrap(),
        )
        .unwrap();
        let spotify = Arc::new(SpotifyClient::from_token_file(token_path));

        let cfg = crate::resolve::testutil::test_config("http://127.0.0.1:9".to_string());
        let base = ServerState::new(cfg).expect("state");
        let inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        let skill = SpotifySkill::new(spotify, Arc::new(PlaybackMemory::new()));
        (skill, OrchestratorContext::new(Arc::new(inner)))
    }

    /// D7: a tool name other than `play_spotify` must fail SILENTLY —
    /// the model picked something spotify cannot serve, and speaking an
    /// "unknown tool" error at the user is worse than saying nothing.
    /// This is one of the two reasons spotify cannot use the shared
    /// command/resolve path (which would raise a SPOKEN `UnknownTool`).
    #[test]
    fn non_spotify_tool_name_is_a_silent_internal_failure() {
        let call = ToolCall {
            name: "play_live_radio".to_string(),
            arguments: serde_json::json!({"station": "radio 4"}),
            ..Default::default()
        };

        let failure = spotify_tool_call_to_dispatch_args(&call, "play radio 4")
            .expect_err("a non-spotify tool name must not dispatch");

        assert_eq!(failure.kind, SkillFailureKind::Internal);
        assert!(
            !failure.speak_error_on_failure,
            "the wrong-tool failure is silent (D7): {failure:?}"
        );
        assert_eq!(failure.tool.as_deref(), Some("play_spotify"));
    }

    /// The other divergence: `heard_text` is required by the tool schema,
    /// but the intent model drops fields (gemma-nvfp4). When it is absent
    /// the utterance stands in, so the turn still plays instead of
    /// becoming a hard failure.
    #[test]
    fn missing_heard_text_falls_back_to_the_utterance() {
        let call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: serde_json::json!({"artist": "charli xcx"}),
            ..Default::default()
        };

        let (q, heard_text) =
            spotify_tool_call_to_dispatch_args(&call, "play charli xcx on spotify")
                .expect("a play_spotify call without heard_text still dispatches");

        assert_eq!(heard_text, "play charli xcx on spotify");
        assert_eq!(q.artist.as_deref(), Some("charli xcx"));
    }

    /// The scoped LLM path's error mapping is the seam this skill shares
    /// with every other scoped skill: an unreachable Ollama must surface
    /// as `OllamaUnreachable` (post_listen speaks the kind-specific TTS),
    /// NOT as a generic `Internal`. Pinned here so the migration onto
    /// `scoped_extract` + the shared `classify_voice_error` cannot quietly
    /// flatten it — and so spotify's extra `.with_tool("play_spotify")`
    /// label on that failure cannot be dropped along the way.
    ///
    /// Port 1 is reserved and refuses instantly, so the chat RPC fails
    /// without a fixture server — the same convention as
    /// `skills::scoped_extract`'s span test (which sets the SAME value,
    /// so the two cannot race each other into a different URL).
    #[tokio::test]
    async fn scoped_llm_path_maps_unreachable_ollama_to_its_own_kind() {
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        let dir = TempDir::new().unwrap();
        let (skill, ctx) = skill_and_ctx(&dir);
        let utt = Utterance::text("play charli xcx on spotify");

        // Up-front guards that the LLM path is the one under test: the
        // utterance really is regex-claimed (that is how dispatch is
        // reached at all), and the client is NOT degraded, so the auth
        // fast-fail above the LLM call does not short-circuit.
        assert!(
            claim_regex_matches(&utt.text),
            "fixture must be claimable, or dispatch is never reached"
        );
        assert!(
            skill.spotify.is_degraded().await.is_none(),
            "a degraded client would return before the scoped LLM call"
        );

        let failure = skill
            .dispatch(&ctx, &utt, Claim::empty())
            .await
            .expect_err("unreachable ollama must fail the dispatch");
        // `OLLAMA_BASE_URL` is deliberately NOT removed: sibling tests in
        // this binary set the same value and run concurrently.

        assert_eq!(failure.kind, SkillFailureKind::OllamaUnreachable);
        assert_eq!(
            failure.tool.as_deref(),
            Some("play_spotify"),
            "the LLM-path failure carries spotify's tool label: {failure:?}"
        );
        // `message` is `err.to_string()` — anyhow's outermost layer here is
        // the request context ("POST http://127.0.0.1:1/api/chat"), with the
        // typed `VoiceError::OllamaUnreachable` underneath it (which is what
        // the downcast above classifies on). Pin the endpoint, which both
        // layers carry.
        assert!(
            failure.message.contains("127.0.0.1:1"),
            "message must name the unreachable endpoint: {:?}",
            failure.message
        );
    }
}
