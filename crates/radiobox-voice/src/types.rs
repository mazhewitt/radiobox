use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Utterance input to the voice intent pipeline. The LLM receives the
/// ASR transcript as a plain text user message.
#[derive(Debug, Clone, Default)]
pub struct Input {
    pub text: Option<String>,
}

impl Input {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.as_deref().is_none_or(str::is_empty)
    }
}

/// Runtime configuration for the voice pipeline.
#[derive(Debug, Clone)]
pub struct VoiceConfig {
    /// Ollama base URL, e.g. `http://localhost:11434`.
    pub ollama_base_url: String,
    /// Model tag to use, e.g. `gemma4:e4b-nvfp4`.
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
                .unwrap_or_else(|_| "gemma4:e4b-nvfp4".to_string()),
            keep_alive: "24h".to_string(),
            request_timeout_secs: 60,
        }
    }
}

impl VoiceConfig {
    /// Config for in-turn intent LLM calls (the aggregator and the scoped
    /// per-skill call sites): identical to [`Default`] except
    /// `request_timeout_secs` is the orchestrator-side intent deadline
    /// (`RADIOBOX_INTENT_LLM_DEADLINE_SECS`, default 15 s).
    ///
    /// The satellite gives up reading `/listen` after 30 s
    /// (`satellite/src/wakeword.py`), so a runaway generation bounded only
    /// by `default()`'s 60 s fails AFTER the user-audible window — the
    /// spoken error goes to a closed socket and the turn is silently
    /// swallowed (prod incident 2026-07-08, see
    /// `.scratch/voice-turn-mixup/03-aggregator-runs-to-satellite-timeout.md`).
    /// Keep this deadline well inside that window: deadline + TTS-dispatch
    /// headroom < satellite read timeout. Warm intent calls run ~0.9–3 s.
    /// The floor is set by a COLD aggregator prefill: ~9.7k prompt tokens at
    /// ~700 tok/s on the M1 Max Mac Studio ≈ 14 s, which the old 10 s
    /// deadline cut off every time (prod 2026-09-15). The recurring
    /// `warmup_prefix` keeps that prefix cached so cold prefills are rare;
    /// 15 s is the backstop for when the cache was evicted anyway.
    /// Non-turn callers (warmup, evals) keep `default()`'s generous 60 s —
    /// cold model loads legitimately exceed any turn deadline.
    pub fn for_intent() -> Self {
        let deadline_secs = std::env::var("RADIOBOX_INTENT_LLM_DEADLINE_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&secs| secs > 0)
            .unwrap_or(15);
        Self {
            request_timeout_secs: deadline_secs,
            ..Self::default()
        }
    }
}

/// Which provider a provider-named resume targets. Lives here (not the
/// orchestrator's `Provider`) so `PlaybackAction` stays in the lower
/// `radiobox-voice` crate; the orchestrator maps it onto `Provider`. See
/// `provider-named-resume`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeTarget {
    Bbc,
    Spotify,
}

/// Playback control actions the model may emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackAction {
    Pause,
    Resume,
    /// Resume a *named* provider ("resume the BBC", "resume Spotify"),
    /// switching `current_provider` to it. Distinct from bare `Resume`
    /// which routes by the current provider. See `provider-named-resume`.
    ResumeProvider(ResumeTarget),
    Stop,
    Next,
    Previous,
    Restart,
    /// Return to the live edge of current live-radio playback (per the
    /// live-radio-rewind-via-manifest-shim change). Triggered by phrases
    /// like "back to live", "go live", "catch up", "return to live".
    BackToLive,
    VolumeUp,
    VolumeDown,
    /// Time-based seek by a signed delta (negative = rewind, positive =
    /// forward). Triggered by phrases like "rewind 5 minutes" or
    /// "fast forward 30 seconds". The orchestrator's
    /// `playback_ops::seek_relative` does the provider routing.
    SeekRelative {
        delta_s: i32,
    },
    /// Absolute volume set in the range 0–10 (maps to 0–100% ALSA mixer).
    /// Triggered by phrases like "set volume 7" or "volume to five".
    VolumeSet(u8),
}

/// Model output after parsing, before entity resolution — the typed tool
/// call from [`crate::tools::tool_call_to_command`]. `playable` reuses the
/// [`ResolvedPlayable`] shape, but entity names are still free-text as the
/// model emitted them: a `LiveStation` carries the spoken station name
/// (e.g. "Radio Four"), not yet a canonical ID. Only
/// [`crate::resolve::resolve`] turns this into a [`ResolvedCommand`], so the
/// orchestrator can still only ever receive a resolved command.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCommand {
    pub playable: ResolvedPlayable,
    pub heard_text: String,
}

/// A resolved playable entity — free-text name swapped for a canonical ID where possible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ResolvedPlayable {
    /// Canonical station ID e.g. `bbc_radio_fourfm`.
    LiveStation(String),
    /// On-demand audio name as the user said it — resolver runs the merged Tier 1 + Tier 3 path.
    Audio {
        name: String,
        /// Verbatim episode-selector token, when the utterance carried one.
        episode: Option<String>,
    },
    /// A listing question about a named programme — the orchestrator
    /// resolves the programme and speaks its newest unheard episodes.
    ListEpisodes {
        name: String,
    },
    /// Free-text search query.
    Search(String),
    Playback(PlaybackAction),
    NowPlaying,
    /// Shopping-list item — orchestrator forwards to the WhatsApp bridge.
    AddToShoppingList(String),
    // voice-timers — orchestrator dispatches directly to TimerService.
    // No entity resolution is needed; the LLM has already converted the
    // duration phrase to seconds.
    StartTimer {
        duration_secs: u64,
    },
    CancelTimer,
    PauseTimer,
    ResumeTimer,
    ExtendTimer {
        delta_secs: u64,
    },
    QueryTimer,
    StopEverything,
    /// Weather forecast — orchestrator does the open-meteo fetch and
    /// composes the prose via Gemma. Horizon is in wire form
    /// (`"today"` / `"tomorrow"` / `"this_week"`). `location` is the
    /// user-supplied place name (verbatim) when they named one; `None`
    /// when the orchestrator should serve the household default.
    WeatherQuery {
        horizon: String,
        location: Option<String>,
    },
    /// Spotify playback via the aggregator path (ASR-degraded safety
    /// net). Orchestrator calls `SpotifyClient::search_structured` +
    /// `play_context` using these fields.
    PlaySpotify {
        track: Option<String>,
        album: Option<String>,
        artist: Option<String>,
        playlist: Option<String>,
        show: Option<String>,
        genre: Option<String>,
        year: Option<String>,
        /// Episode selector for a resolved show (ordinal / relative-date
        /// token). Only meaningful with `show`. See
        /// `add-spotify-episode-selector`.
        episode: Option<String>,
        query: Option<String>,
    },
    /// Arithmetic expression — orchestrator evaluates deterministically.
    Calculate {
        expression: String,
    },
    /// Unit conversion — orchestrator applies alias + factor table.
    Convert {
        value: f64,
        from_unit: String,
        to_unit: String,
        ingredient: Option<String>,
    },
    /// Household waste-collection lookup. `stream` is the canonical
    /// stream id (`karton`, `papier`, `kehricht`, `gruengut`,
    /// `christbaum`, `laub`, `sonderabfall_kuesnacht`) or `any` for
    /// "what's the next collection?".
    WasteCollectionQuery {
        stream: String,
    },
    /// Voice control for a configured lighting zone. Carries the canonical
    /// zone name (alias-resolved by the LLM) and either the binary state
    /// (`description: None`) or a colour/white/scene `description` the
    /// orchestrator resolves deterministically (`on` ignored in that case).
    ControlLightsZoneSet {
        zone: String,
        on: bool,
        #[serde(default)]
        description: Option<String>,
    },
    /// Voice-help lookup — no entity resolution needed; the orchestrator's
    /// `HelpCatalog` applies the exact-subtopic → topic-basics → overview
    /// ladder at dispatch.
    Help {
        #[serde(default)]
        topic: Option<String>,
        #[serde(default)]
        subtopic: Option<String>,
    },
}

/// Command after entity resolution — ready for the orchestrator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[cfg(test)]
mod intent_deadline_tests {
    use super::VoiceConfig;

    /// 15 s, not 10: a cold aggregator prefill (~9.7k tokens at ~700 tok/s
    /// on the M1 Max Mac Studio) needs ~14 s, and 10 s fired on every one
    /// of them. Must stay well inside the satellite's 30 s `/listen` read
    /// timeout.
    #[test]
    fn for_intent_defaults_to_fifteen_seconds() {
        std::env::remove_var("RADIOBOX_INTENT_LLM_DEADLINE_SECS");
        assert_eq!(VoiceConfig::for_intent().request_timeout_secs, 15);
    }
}
