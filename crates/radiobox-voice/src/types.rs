use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Utterance input to the voice intent pipeline. Either field may be set;
/// at least one must be. When both are present (the ASR-success + audio
/// case), the LLM receives both in one multimodal user message — the
/// transcript as the primary signal, the WAV as a disambiguation channel
/// (lets the model resolve ASR mistranscriptions like "oat milk" →
/// "out of milk").
#[derive(Debug, Clone, Default)]
pub struct Input {
    pub text: Option<String>,
    pub audio: Option<Vec<u8>>,
}

impl Input {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            audio: None,
        }
    }

    pub fn audio(audio: Vec<u8>) -> Self {
        Self {
            text: None,
            audio: Some(audio),
        }
    }

    pub fn text_with_audio(text: impl Into<String>, audio: Vec<u8>) -> Self {
        Self {
            text: Some(text.into()),
            audio: Some(audio),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.as_deref().is_none_or(str::is_empty) && self.audio.is_none()
    }
}

/// Runtime configuration for the voice pipeline.
#[derive(Debug, Clone)]
pub struct VoiceConfig {
    /// Ollama base URL, e.g. `http://localhost:11434`.
    pub ollama_base_url: String,
    /// Model tag to use, e.g. `gemma4:e4b`.
    pub model: String,
    /// keep_alive passed on every request (e.g. `"24h"` or `"-1"`).
    pub keep_alive: String,
    /// Request timeout in seconds.
    pub request_timeout_secs: u64,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            ollama_base_url: std::env::var("OLLAMA_BASE_URL")
                .unwrap_or_else(|_| "http://localhost:11434".to_string()),
            model: std::env::var("RADIOBOX_VOICE_MODEL")
                .unwrap_or_else(|_| "gemma4:e4b".to_string()),
            keep_alive: "24h".to_string(),
            request_timeout_secs: 60,
        }
    }
}

/// Playback control actions the model may emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackAction {
    Pause,
    Resume,
    Stop,
    Next,
    Previous,
    Restart,
    VolumeUp,
    VolumeDown,
}

/// Model output after parsing — entity names are still free-text as the
/// model emitted them (e.g. "Radio Four", "Desert Island Disks").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum Command {
    PlayLiveRadio {
        station: String,
        heard_text: String,
    },
    PlayAudio {
        name: String,
        heard_text: String,
    },
    Search {
        query: String,
        heard_text: String,
    },
    PlaybackControl {
        action: PlaybackAction,
        heard_text: String,
    },
    NowPlaying {
        heard_text: String,
    },
    AddToShoppingList {
        item: String,
        heard_text: String,
    },
    // voice-timers — atomic timer commands selected directly by Gemma.
    StartTimer {
        duration_secs: u64,
        heard_text: String,
    },
    CancelTimer {
        heard_text: String,
    },
    PauseTimer {
        heard_text: String,
    },
    ResumeTimer {
        heard_text: String,
    },
    ExtendTimer {
        delta_secs: u64,
        heard_text: String,
    },
    QueryTimer {
        heard_text: String,
    },
    StopEverything {
        heard_text: String,
    },
    /// Weather forecast for the household's default location. The
    /// orchestrator fetches the structured forecast and composes the
    /// spoken reply — the model only picks the horizon. Wire-format
    /// horizon string (`"today"`, `"tomorrow"`, `"this_week"`).
    WeatherQuery {
        horizon: String,
        heard_text: String,
    },
    /// Spotify playback. Aggregator-routed safety net for ASR-degraded
    /// turns (the primary path is the regex-claimed `SpotifySkill`
    /// with its own scoped LLM call). The orchestrator passes these
    /// fields verbatim to `SpotifyClient::search_structured`.
    PlaySpotify {
        track: Option<String>,
        album: Option<String>,
        artist: Option<String>,
        playlist: Option<String>,
        genre: Option<String>,
        year: Option<String>,
        query: Option<String>,
        heard_text: String,
    },
}

impl Command {
    pub fn tool_name(&self) -> &'static str {
        match self {
            Command::PlayLiveRadio { .. } => "play_live_radio",
            Command::PlayAudio { .. } => "play_audio",
            Command::Search { .. } => "search_bbc_sounds",
            Command::PlaybackControl { .. } => "playback_control",
            Command::NowPlaying { .. } => "now_playing",
            Command::AddToShoppingList { .. } => "add_to_shopping_list",
            Command::StartTimer { .. } => "start_timer",
            Command::CancelTimer { .. } => "cancel_timer",
            Command::PauseTimer { .. } => "pause_timer",
            Command::ResumeTimer { .. } => "resume_timer",
            Command::ExtendTimer { .. } => "extend_timer",
            Command::QueryTimer { .. } => "query_timer",
            Command::StopEverything { .. } => "stop_everything",
            Command::WeatherQuery { .. } => "weather_query",
            Command::PlaySpotify { .. } => "play_spotify",
        }
    }

    pub fn heard_text(&self) -> &str {
        match self {
            Command::PlayLiveRadio { heard_text, .. }
            | Command::PlayAudio { heard_text, .. }
            | Command::Search { heard_text, .. }
            | Command::PlaybackControl { heard_text, .. }
            | Command::NowPlaying { heard_text }
            | Command::AddToShoppingList { heard_text, .. }
            | Command::StartTimer { heard_text, .. }
            | Command::CancelTimer { heard_text }
            | Command::PauseTimer { heard_text }
            | Command::ResumeTimer { heard_text }
            | Command::ExtendTimer { heard_text, .. }
            | Command::QueryTimer { heard_text }
            | Command::StopEverything { heard_text }
            | Command::WeatherQuery { heard_text, .. }
            | Command::PlaySpotify { heard_text, .. } => heard_text,
        }
    }
}

/// A resolved playable entity — free-text name swapped for a canonical ID where possible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResolvedPlayable {
    /// Canonical station ID e.g. `bbc_radio_fourfm`.
    LiveStation(String),
    /// On-demand audio name as the user said it — resolver runs the merged Tier 1 + Tier 3 path.
    Audio(String),
    /// Free-text search query.
    Search(String),
    Playback(PlaybackAction),
    NowPlaying,
    /// Shopping-list item — orchestrator forwards to the WhatsApp bridge.
    AddToShoppingList(String),
    // voice-timers — orchestrator dispatches directly to TimerService.
    // No entity resolution is needed; the LLM has already converted the
    // duration phrase to seconds.
    StartTimer { duration_secs: u64 },
    CancelTimer,
    PauseTimer,
    ResumeTimer,
    ExtendTimer { delta_secs: u64 },
    QueryTimer,
    StopEverything,
    /// Weather forecast — orchestrator does the open-meteo fetch and
    /// composes the prose via Gemma. Horizon is in wire form
    /// (`"today"` / `"tomorrow"` / `"this_week"`).
    WeatherQuery { horizon: String },
    /// Spotify playback via the aggregator path (ASR-degraded safety
    /// net). Orchestrator calls `SpotifyClient::search_structured` +
    /// `play_context` using these fields.
    PlaySpotify {
        track: Option<String>,
        album: Option<String>,
        artist: Option<String>,
        playlist: Option<String>,
        genre: Option<String>,
        year: Option<String>,
        query: Option<String>,
    },
}

/// Command after entity resolution — ready for the orchestrator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedCommand {
    pub playable: ResolvedPlayable,
    pub heard_text: String,
}

#[derive(Debug, Error)]
pub enum VoiceError {
    #[error("ollama unreachable at {base_url}: {source}")]
    OllamaUnreachable {
        base_url: String,
        #[source]
        source: reqwest::Error,
    },

    #[error(
        "model did not pick any tool — it replied with prose: {reply:?} (heard nothing structured)"
    )]
    NoToolCall { reply: String },

    #[error("unknown tool name '{name}' returned by the model")]
    UnknownTool { name: String },

    #[error("tool '{tool}' is missing required argument '{arg}'")]
    MissingArgument { tool: String, arg: String },

    #[error("tool '{tool}' argument '{arg}' has the wrong type or value (got {got:?})")]
    BadArgument {
        tool: String,
        arg: String,
        got: String,
    },

    #[error(
        "could not resolve {kind} '{name}' — model picked '{tool}' but the entity is not in our \
         mapping"
    )]
    UnresolvedEntity {
        kind: &'static str,
        name: String,
        tool: &'static str,
    },
}
