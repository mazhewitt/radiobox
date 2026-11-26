//! Kev's probability bands (openspec change `kev-ranker`, design D3).
//!
//! A ranker pick with p ≥ `play_at` plays; `ask_at` ≤ p < `play_at` asks
//! (`ConfirmTrigger::Unsure`); p < `ask_at` refuses as `llm_none`. A `none`
//! answer refuses at any p (design D4). A pick with no probability (the Gemma
//! ranker) is not banded: it plays, as it always has.

use crate::config::subsystems::EnvLookup;

/// The play and ask thresholds, read once at boot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RankerBands {
    pub play_at: f32,
    pub ask_at: f32,
}

/// Where a ranker pick's probability falls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Play,
    Ask,
    Refuse,
}

impl Band {
    /// The `ranker_band` log value.
    pub fn as_str(self) -> &'static str {
        match self {
            Band::Play => "play",
            Band::Ask => "ask",
            Band::Refuse => "refuse",
        }
    }
}

impl Default for RankerBands {
    /// 0.6 / 0.4: the cut with no wrong plays and the fewest false refusals on
    /// the spike rows (design D3).
    fn default() -> Self {
        Self {
            play_at: 0.6,
            ask_at: 0.4,
        }
    }
}

impl RankerBands {
    /// The band for a title Kev chose with probability `p`.
    pub fn band(&self, p: f32) -> Band {
        if p >= self.play_at {
            Band::Play
        } else if p >= self.ask_at {
            Band::Ask
        } else {
            Band::Refuse
        }
    }

    /// `RADIOBOX_KEV_PLAY_AT` / `RADIOBOX_KEV_ASK_AT` over the defaults.
    ///
    /// If either value is unparseable or outside 0 to 1, or `ask_at` > `play_at`,
    /// BOTH fall back to the defaults and a warning is logged: half a custom pair
    /// is not a band anyone chose.
    pub fn from_lookup(get: EnvLookup<'_>) -> Self {
        let d = Self::default();
        let read = |key: &str, default: f32| -> Option<f32> {
            match get(key) {
                None => Some(default),
                Some(v) => v
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|x| (0.0..=1.0).contains(x)),
            }
        };
        match (
            read("RADIOBOX_KEV_PLAY_AT", d.play_at),
            read("RADIOBOX_KEV_ASK_AT", d.ask_at),
        ) {
            (Some(play_at), Some(ask_at)) if ask_at <= play_at => Self { play_at, ask_at },
            _ => {
                tracing::warn!(
                    play_at = ?get("RADIOBOX_KEV_PLAY_AT"),
                    ask_at = ?get("RADIOBOX_KEV_ASK_AT"),
                    "invalid Kev ranker bands; using the defaults {} / {}",
                    d.play_at,
                    d.ask_at
                );
                d
            }
        }
    }
}

#[cfg(test)]
#[path = "ranker_bands_tests.rs"]
mod tests;
