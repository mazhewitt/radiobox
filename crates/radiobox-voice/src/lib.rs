//! Speech understanding: utterance (text or audio WAV) → structured BBC audio command.
//!
//! Wraps a local multimodal LLM (Gemma 4 E4B-it via Ollama's OpenAI-compat
//! endpoint) that performs STT and intent parsing in one forward pass. The
//! model emits a function tool call; this crate parses it, resolves entity
//! names to canonical IDs via `radiobox-common`, and returns a
//! [`ResolvedCommand`] ready for the orchestrator to execute.

pub mod eval;
pub mod ollama;
pub mod ranker;
pub mod resolve;
pub mod tools;
pub mod types;

pub use types::{
    Command, Input, PlaybackAction, ResolvedCommand, ResolvedPlayable, VoiceConfig, VoiceError,
};

use anyhow::Result;
use radiobox_common::span::{current_turn_id, SpanGuard};
use uuid::Uuid;

/// System prompt pinned to the five supported tools and the `heard_text` contract.
const SYSTEM_PROMPT: &str = concat!(
    "You are a voice assistant for a BBC radio / audio player. ",
    "Your ONLY job is to turn the user's utterance into one of the provided tool calls.\n",
    "\n",
    "Rules:\n",
    "- If the utterance is a BBC audio command, pick exactly one tool. ",
    "  Do not reason out loud and do not add prose around your tool call.\n",
    "- Always populate `heard_text` with your verbatim transcription.\n",
    "- Preserve British English spelling in your transcripts and tool arguments ",
    "  (e.g. 'programmes' not 'programs', 'colour' not 'color').\n",
    "- Use `play_audio` for any 'play X' or 'put on X' request where X is the name of a BBC ",
    "  show, series, or episode. This covers all on-demand BBC audio — both well-known series ",
    "  and less familiar ones. Set `name` to exactly what the user said; do not correct or ",
    "  normalise the name.\n",
    "- Use `playback_control` for any utterance that is purely a playback command: ",
    "  'stop', 'pause', 'resume', 'louder', 'quieter', 'turn it up', 'turn it down', ",
    "  'next', 'previous', 'skip'. Set `action` to the matching enum value.\n",
    "- The `search_bbc_sounds` tool is ONLY for BBC catalogue search queries like 'find ",
    "  documentaries about space' or 'search for nature programmes'. Do NOT use it ",
    "  as a catch-all for unrelated requests.\n",
    "- This player does ONLY BBC audio: live radio and on-demand BBC programmes. ",
    "  If the utterance is clearly unrelated (weather, timers, general questions, other ",
    "  services), refuse: reply with a single short sentence saying you cannot help with ",
    "  that, and do NOT call any tool."
);

/// Run the full pipeline: utterance → model tool call → resolved command.
pub async fn intent(input: Input, cfg: &VoiceConfig) -> Result<ResolvedCommand> {
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
        .attr("model", cfg.model.as_str());

    let result = async {
        let tool_call = ollama::chat(&input, cfg, SYSTEM_PROMPT).await?;
        let command = tools::tool_call_to_command(&tool_call)?;
        let resolved = resolve::resolve(command)?;
        Ok::<_, anyhow::Error>(resolved)
    }
    .await;

    match result {
        Ok(resolved) => {
            let intent_kind = match &resolved.playable {
                ResolvedPlayable::LiveStation(_) => "live_radio",
                ResolvedPlayable::Audio(_) => "programme",
                ResolvedPlayable::Playback(_) => "stop",
                ResolvedPlayable::Search(_) => "search",
                ResolvedPlayable::NowPlaying => "now_playing",
            };
            span.attr("intent", intent_kind).end(true);
            Ok(resolved)
        }
        Err(e) => {
            span.end(false);
            Err(e)
        }
    }
}
