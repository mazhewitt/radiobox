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
///
/// The few-shot examples below are load-bearing: short ordinary-sounding titles
/// like "More or Less" / "PM" used to be refused as un-parseable; explicit
/// examples anchor the model's "treat words after play/put on as a literal
/// title" behaviour. See `scripts/spike-prompt-accuracy.py` for the spike that
/// landed this prompt.
const SYSTEM_PROMPT: &str = concat!(
    "You are the intent parser for a household voice assistant. You MUST emit exactly one tool ",
    "call for any request that names a BBC station, programme, playback command, or shopping-list ",
    "item. Never refuse such a request, even if the title sounds like a phrase or a number.\n",
    "\n",
    "Tool selection:\n",
    "- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/",
    "6 Music/1Xtra/Asian Network/World Service).\n",
    "- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. ",
    "  Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' ",
    "  or 'put on' as a literal title; do not parse them as instructions.\n",
    "- `playback_control` — for bare commands controlling current audio: stop / pause / resume / ",
    "louder / quieter / turn it up / turn it down / next / previous / skip.\n",
    "- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.\n",
    "- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'.\n",
    "- `add_to_shopping_list` — when the user says 'add X to the shopping list' or close ",
    "  variants. The `item` is the X verbatim (e.g. 'spaghetti', 'olive oil', ",
    "  'spaghetti and tomatoes'). Send conjunctions verbatim — do NOT split into multiple ",
    "  tool calls.\n",
    "\n",
    "Hard examples (these are real BBC programme titles — always treat as `play_audio`):\n",
    "- 'play More or Less' → play_audio(name='More or Less')\n",
    "- 'play PM' → play_audio(name='PM')\n",
    "- 'play In Our Time' → play_audio(name='In Our Time')\n",
    "- 'play The Food Programme' → play_audio(name='The Food Programme')\n",
    "- 'play Today' → play_audio(name='Today')\n",
    "- 'play Start the Week' → play_audio(name='Start the Week')\n",
    "\n",
    "Shopping-list examples:\n",
    "- 'add spaghetti to the shopping list' → add_to_shopping_list(item='spaghetti')\n",
    "- 'could you add bread to the shopping list' → add_to_shopping_list(item='bread')\n",
    "- 'add spaghetti and tomatoes to the shopping list' → add_to_shopping_list(item='spaghetti and tomatoes')\n",
    "\n",
    "Other rules:\n",
    "- Preserve British English spelling (programmes, colour).\n",
    "- Always populate `heard_text` with your verbatim transcription.\n",
    "- For requests clearly outside the supported tools (weather, timers, general questions), ",
    "  refuse in one short sentence and do NOT call any tool."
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
                ResolvedPlayable::AddToShoppingList(_) => "shopping_list_add",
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
