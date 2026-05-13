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
pub mod skill;
pub mod tools;
pub mod types;

pub use skill::{
    Confirmation, IntentVia, Skill, SkillContext, SkillFailure, SkillFailureKind, SkillOutcome,
    Utterance,
};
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
    "call for any request that names a BBC station, programme, playback command, shopping-list ",
    "item, kitchen timer, or weather forecast. Never refuse such a request, even if the title \
    sounds like a phrase or a number.\n",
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
    "- `start_timer` — for 'set a timer', 'set a timer for N', 'start a N-minute timer'. ",
    "  Convert the duration phrase to TOTAL SECONDS in `duration_secs`.\n",
    "- `cancel_timer` / `pause_timer` / `resume_timer` — when the user says 'cancel the timer', ",
    "  'stop the timer', 'pause the timer', 'resume the timer'. 'cancel timer' / 'stop timer' / ",
    "  'stop the timer' all map to `cancel_timer`. The object 'timer' MUST be present — bare ",
    "  'pause' or bare 'stop' is `playback_control`, NOT a timer command.\n",
    "- `extend_timer` — for 'add N minutes', 'add N minutes to the timer', 'give it another N ",
    "  minutes'. Convert to total seconds in `delta_secs`.\n",
    "- `query_timer` — for 'how long left', 'how much time left', 'how much time on the timer'.\n",
    "- `stop_everything` — ONLY for the literal panic verbs 'stop everything' / 'shut up' / ",
    "  'cancel everything'. Bare 'stop' is `playback_control`, not this.\n",
    "- `weather_query` — when the user asks about the weather, temperature, forecast, or rain. ",
    "  Pick `horizon='today'` for 'today', 'right now', 'this morning', or when no horizon is ",
    "  given. Pick `horizon='tomorrow'` for 'tomorrow'. Pick `horizon='this_week'` for 'this ",
    "  week', 'for the week', 'this weekend', or any multi-day phrasing.\n",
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
    "Timer examples (always emit a tool call — NEVER refuse):\n",
    "- 'set a 10 minute timer' → start_timer(duration_secs=600)\n",
    "- 'set a timer for 10 minutes' → start_timer(duration_secs=600)\n",
    "- 'set a one minute timer' → start_timer(duration_secs=60)\n",
    "- 'set a timer for ten minutes' → start_timer(duration_secs=600)\n",
    "- 'set a timer for twenty-five minutes' → start_timer(duration_secs=1500)\n",
    "- 'set a half hour timer' → start_timer(duration_secs=1800)\n",
    "- 'set a timer for an hour and a half' → start_timer(duration_secs=5400)\n",
    "- 'set a 30 second timer' → start_timer(duration_secs=30)\n",
    "- 'cancel the timer' → cancel_timer()\n",
    "- 'stop the timer' → cancel_timer()\n",
    "- 'stop timer' → cancel_timer()\n",
    "- 'pause the timer' → pause_timer()\n",
    "- 'resume the timer' → resume_timer()\n",
    "- 'add 5 minutes' → extend_timer(delta_secs=300)\n",
    "- 'add 5 minutes to the timer' → extend_timer(delta_secs=300)\n",
    "- 'how long left' → query_timer()\n",
    "- 'how much time left' → query_timer()\n",
    "- 'stop everything' → stop_everything()\n",
    "- 'shut up' → stop_everything()\n",
    "\n",
    "Weather examples (always emit a tool call):\n",
    "- 'what's the weather' → weather_query(horizon='today')\n",
    "- 'what's the weather today' → weather_query(horizon='today')\n",
    "- 'what's the weather like today' → weather_query(horizon='today')\n",
    "- 'how warm is it' → weather_query(horizon='today')\n",
    "- 'is it going to rain' → weather_query(horizon='today')\n",
    "- 'what's the weather tomorrow' → weather_query(horizon='tomorrow')\n",
    "- 'is it going to rain tomorrow' → weather_query(horizon='tomorrow')\n",
    "- 'give me the weather forecast for tomorrow' → weather_query(horizon='tomorrow')\n",
    "- 'what's the weather like this week' → weather_query(horizon='this_week')\n",
    "- 'what's this week's weather forecast' → weather_query(horizon='this_week')\n",
    "- 'what's the forecast for the week' → weather_query(horizon='this_week')\n",
    "\n",
    "Critical disambiguation:\n",
    "- 'stop' (bare) → playback_control(action='stop'), NOT cancel_timer or stop_everything\n",
    "- 'pause' (bare) → playback_control(action='pause'), NOT pause_timer\n",
    "- 'resume' (bare) → playback_control(action='resume'), NOT resume_timer\n",
    "- The word 'timer' MUST appear (or 'everything'/'shut up' for the panic verb) for any \n",
    "  *_timer or stop_everything tool to be appropriate.\n",
    "\n",
    "Other rules:\n",
    "- Preserve British English spelling (programmes, colour).\n",
    "- Always populate `heard_text` with your verbatim transcription.\n",
    "- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', \n",
    "  'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase \n",
    "  is the trigger — never refuse or call a tool because of it.\n",
    "- For requests clearly outside the supported tools (general questions, jokes, news), refuse ",
    "  in one short sentence and do NOT call any tool."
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
                ResolvedPlayable::StartTimer { .. } => "timer_set",
                ResolvedPlayable::CancelTimer => "timer_cancel",
                ResolvedPlayable::PauseTimer => "timer_pause",
                ResolvedPlayable::ResumeTimer => "timer_resume",
                ResolvedPlayable::ExtendTimer { .. } => "timer_extend",
                ResolvedPlayable::QueryTimer => "timer_query",
                ResolvedPlayable::StopEverything => "stop_everything",
                ResolvedPlayable::WeatherQuery { .. } => "weather_query",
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
