//! Speech understanding: utterance (text or audio WAV) → structured BBC audio command.
//!
//! Wraps a local multimodal LLM (Gemma 4 E4B-it via Ollama's OpenAI-compat
//! endpoint) that performs STT and intent parsing in one forward pass. The
//! model emits a function tool call; this crate parses it, resolves entity
//! names to canonical IDs via `radiobox-common`, and returns a
//! [`ResolvedCommand`] ready for the orchestrator to execute.

pub mod eval;
pub mod ollama;
pub mod resolve;
pub mod tools;
pub mod types;

pub use types::{
    Command, Input, PlaybackAction, ResolvedCommand, ResolvedPlayable, VoiceConfig, VoiceError,
};

use anyhow::Result;

/// System prompt pinned to the six supported tools and the `heard_text` contract.
const SYSTEM_PROMPT: &str = "You are a voice assistant for a BBC audio player. \
The user will speak (or type) a short command. Pick exactly one of the provided \
tools and call it with the correct arguments. Always populate `heard_text` with \
your verbatim transcription of the user's utterance (or the input text). \
Do not reply in prose. Do not reason out loud. If the utterance is not a BBC \
audio command, still pick the closest tool and let the downstream resolver \
reject it.";

/// Run the full pipeline: utterance → model tool call → resolved command.
pub async fn intent(input: Input, cfg: &VoiceConfig) -> Result<ResolvedCommand> {
    let tool_call = ollama::chat(&input, cfg, SYSTEM_PROMPT).await?;
    let command = tools::tool_call_to_command(&tool_call)?;
    let resolved = resolve::resolve(command)?;
    Ok(resolved)
}
