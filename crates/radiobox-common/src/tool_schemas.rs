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
    /// Optional episode selector token, verbatim from the utterance
    /// ("previous", "next", "last saturday", ...). Absent for a plain
    /// programme request.
    #[serde(default)]
    pub episode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchBbcSoundsArgs {
    pub query: String,
    pub heard_text: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackControlRequestAction {
    Pause,
    Resume,
    Stop,
    Next,
    Previous,
    Restart,
    /// Return to live edge of live-radio playback (see live-radio-rewind-via-
    /// manifest-shim change).
    BackToLive,
    VolumeUp,
    VolumeDown,
    /// Absolute volume set. `level` lives on the parent
    /// [`PlaybackControlArgs`] — integer 0–10 (mapped to 0–100% host percent).
    VolumeSet,
    /// Time-based seek. `delta_s` lives on the parent
    /// [`PlaybackControlArgs`] — signed integer seconds (negative =
    /// rewind, positive = forward).
    SeekRelative,
    /// Resume a *named* provider ("resume the BBC", "resume Spotify").
    /// `target` lives on the parent [`PlaybackControlArgs`]. Switches the
    /// active provider to the named one. See `provider-named-resume`.
    ResumeProvider,
}

/// Which provider a `ResumeProvider` action targets. Lives in `radiobox-common`
/// (not `radiobox-voice`'s `ResumeTarget`) so the MCP tool schema can name it;
/// the orchestrator maps the two. See `provider-named-resume`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeProviderTarget {
    Bbc,
    Spotify,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackControlArgs {
    pub action: PlaybackControlRequestAction,
    pub heard_text: String,
    /// Required for `SeekRelative`; ignored otherwise. Signed integer
    /// seconds (negative = rewind, positive = forward).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_s: Option<i32>,
    /// Required for `VolumeSet`; ignored otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    /// Required for `ResumeProvider`; ignored otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<ResumeProviderTarget>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub heard_text: String,
}

// Tool schemas moved to `radiobox_common::skill_prompts` (slice S2.5) so
// per-skill ownership lives in one place. This module retains only the
// typed argument structs above — they are the wire contract for the
// `ollama` → skill boundary and stay shared between `radiobox-voice`
// (which deserialises tool-call arguments) and `radiobox-orchestrator`
// (which dispatches them).

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_control_request_action_restart_serialises_to_snake_case() {
        let s = serde_json::to_string(&PlaybackControlRequestAction::Restart).unwrap();
        assert_eq!(s, "\"restart\"");
    }

    #[test]
    fn playback_control_request_action_restart_deserialises() {
        let a: PlaybackControlRequestAction = serde_json::from_str("\"restart\"").unwrap();
        assert!(matches!(a, PlaybackControlRequestAction::Restart));
    }
}
