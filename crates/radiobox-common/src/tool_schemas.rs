use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayLiveRadioArgs {
    pub station: String,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayAudioArgs {
    pub name: String,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchBbcSoundsArgs {
    pub query: String,
    pub heard_text: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackControlRequestAction {
    Pause,
    Resume,
    Stop,
    VolumeUp,
    VolumeDown,
    Next,
    Previous,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackControlArgs {
    pub action: PlaybackControlRequestAction,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddToShoppingListArgs {
    pub item: String,
    pub heard_text: String,
}

// voice-timers — atomic timer tools. Gemma converts natural language
// duration phrases ("ten minutes", "twenty-five minute timer") to
// seconds in `duration_secs` / `delta_secs`. The orchestrator dispatches
// directly to TimerService with no further parsing. See
// `openspec/changes/voice-timers/design.md` (Decision 1, revised).

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartTimerArgs {
    pub duration_secs: u64,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PauseTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtendTimerArgs {
    pub delta_secs: u64,
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryTimerArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopEverythingArgs {
    pub heard_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherQueryArgs {
    pub horizon: String,
    pub heard_text: String,
}

// Tool schemas moved to `radiobox_common::skill_prompts` (slice S2.5) so
// per-skill ownership lives in one place. This module retains only the
// typed argument structs above — they are the wire contract for the
// `ollama` → skill boundary and stay shared between `radiobox-voice`
// (which deserialises tool-call arguments) and `radiobox-orchestrator`
// (which dispatches them).
