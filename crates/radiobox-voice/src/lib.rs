//! Speech understanding: transcript → structured BBC audio command.
//!
//! Wraps a local text-only LLM (Gemma 4 E4B via Ollama's OpenAI-compat
//! endpoint) for intent parsing. ASR happens upstream in the orchestrator;
//! this crate receives the transcript, calls the LLM, parses the emitted
//! function tool call, resolves entity names to canonical IDs via
//! `radiobox-common`, and returns a [`ResolvedCommand`] ready for the
//! orchestrator to execute.

pub mod corpus_replay;
pub mod eval;
pub mod kev;
pub mod ollama;
pub mod ranker;
pub mod resolve;
mod seek_action;
pub mod results;
pub mod skill;
pub mod tools;
pub mod types;

pub use skill::{
    Confirmation, IntentVia, Skill, SkillContext, SkillFailure, SkillFailureKind, SkillManifest,
    SkillOutcome, Utterance,
};
pub use types::{
    Input, ParsedCommand, PlaybackAction, ResolvedCommand, ResolvedPlayable, ResumeTarget,
    VoiceConfig, VoiceError,
};

use anyhow::Result;
use radiobox_common::span::{current_turn_id, SpanGuard};
use uuid::Uuid;

/// Run the full pipeline: utterance → model tool call → resolved command.
///
/// Convenience entry point for CLI/test callers that don't carry an
/// orchestrator-side `LlmAggregate`. The default prompt + tools come from
/// [`radiobox_common::skill_prompts::default_intent_prompt`] /
/// [`radiobox_common::skill_prompts::default_intent_tools`], which mirror
/// what `LlmFallthroughSkill` assembles at runtime. The orchestrator
/// runtime path bypasses this function and calls `ollama::chat` directly
/// with its cached aggregate.
pub async fn intent(input: Input, cfg: &VoiceConfig) -> Result<ResolvedCommand> {
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span =
        SpanGuard::start("orchestrator", "voice.intent", turn_id).attr("model", cfg.model.as_str());

    let system_prompt = radiobox_common::skill_prompts::default_intent_prompt();
    let tools = radiobox_common::skill_prompts::default_intent_tools();

    let result = async {
        // Aggregator-equivalent path (full default prompt + tools), so
        // think: true to match production routing of the same shape.
        let tool_call = ollama::chat(&input, cfg, &system_prompt, &tools, true).await?;
        let command = tools::tool_call_to_command(&tool_call)?;
        let resolved = resolve::resolve(command)?;
        Ok::<_, anyhow::Error>(resolved)
    }
    .await;

    match result {
        Ok(resolved) => {
            let intent_kind = match &resolved.playable {
                ResolvedPlayable::LiveStation(_) => "live_radio",
                ResolvedPlayable::Audio { .. } => "programme",
                ResolvedPlayable::Playback(_) => "stop",
                ResolvedPlayable::ListEpisodes { .. } => "list_episodes",
                ResolvedPlayable::NowPlaying => "now_playing",
                ResolvedPlayable::AddToShoppingList(_) => "shopping_list_add",
                ResolvedPlayable::StartTimer { .. } => "timer_set",
                ResolvedPlayable::CancelTimer => "timer_cancel",
                ResolvedPlayable::PauseTimer => "timer_pause",
                ResolvedPlayable::ResumeTimer => "timer_resume",
                ResolvedPlayable::ExtendTimer { .. } => "timer_extend",
                ResolvedPlayable::QueryTimer => "timer_query",
                ResolvedPlayable::StopEverything => "stop_everything",
                ResolvedPlayable::WeatherQuery { .. } => "weather_query",
                ResolvedPlayable::PlaySpotify { .. } => "play_spotify",
                ResolvedPlayable::Calculate { .. } => "calculate",
                ResolvedPlayable::Convert { .. } => "convert",
                ResolvedPlayable::WasteCollectionQuery { .. } => "waste_collection_query",
                ResolvedPlayable::ControlLightsZoneSet { .. } => "control_lights_zone_set",
                ResolvedPlayable::Help { .. } => "help",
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
