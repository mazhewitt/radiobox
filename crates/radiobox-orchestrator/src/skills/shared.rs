//! Shared helpers across skill modules: chime override, activation-args
//! formatter, and utterance normalisation. Each skill owns its own
//! dispatch; this module exists for the pieces that are genuinely
//! cross-cutting.

use std::sync::LazyLock;

use radiobox_voice::skill::{IntentVia, SkillOutcome};
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::{json, Value};

use super::OrchestratorContext;

/// Lowercase, strip punctuation, collapse internal whitespace, and drop a
/// leading filler word/phrase so per-skill patterns don't have to enumerate
/// them.
///
/// The filler set includes discourse particles (`please`, `okay`, `hey`, …)
/// and the wake-word j-word set (`jarvis`, `java`, `javid`, `jevis`,
/// `jeremy`, `jericho`, `jarbis`). The j-word set mirrors the fallback
/// branch of [`crate::wake_phrase`]'s strip regex (`j\w+`) that is applied
/// upstream on the wakeword pipeline path. Including it here keeps `/say`
/// and corpus-replay paths in regex parity with the wakeword path: both
/// normalise `"Jarvis, stop"` to `"stop"` before the per-skill regex runs.
///
/// A bare wake-word with no following separator (e.g., `"jarvis"` alone)
/// does **not** match the filler strip, so it normalises to `"jarvis"`,
/// fails any playback regex, and routes to the picker/aggregator — the
/// correct behaviour for a wake-only utterance.
pub(crate) fn normalise_utterance(s: &str) -> String {
    let lower = s.to_lowercase();
    let no_punct = PUNCT_RE.replace_all(&lower, " ");
    let no_lead_filler = FILLER_LEAD_RE.replace(&no_punct, "").into_owned();
    WHITESPACE_RE
        .replace_all(&no_lead_filler, " ")
        .trim()
        .to_string()
}

static FILLER_LEAD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:please|okay|ok|yeah|yes|um|uh|er|hey|jarvis|java|javid|jevis|jeremy|jericho|jarbis)[,.!?\s\-]+").unwrap()
});
static WHITESPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static PUNCT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.,!?;:]").unwrap());

/// voice-timers §4.6 (chime context override, Decision 4): while a chime
/// is firing, "stop" silences the alarm rather than the radio. Both
/// `PlaybackControlSkill` (regex path) and `BbcSkill` (LLM path) call
/// this before dispatching so the behaviour is consistent regardless of
/// how the stop reached us.
pub(crate) async fn chime_override_for_stop(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
) -> Option<SkillOutcome> {
    if !matches!(
        resolved.playable,
        ResolvedPlayable::Playback(PlaybackAction::Stop)
    ) {
        return None;
    }
    if !ctx.state.chime.is_active() {
        return None;
    }
    ctx.state.chime.silence().await;
    Some(SkillOutcome {
        via: IntentVia::Regex,
        tool: Some("silence_chime".to_string()),
        result: json!({
            "command": "silence_chime",
            "heard_text": resolved.heard_text,
        }),
        confirmation: None,
        activation_args: json!({}),
        attributed_skill: Some("stop-everything"),
        follow_up: None,
    })
}

/// Build the structured `args` value for an activation record. Mirrors the
/// MCP tool contract.
pub(crate) fn activation_args_for(resolved: &ResolvedCommand) -> Value {
    match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => json!({ "station": id }),
        ResolvedPlayable::Audio { name, .. } => json!({ "name": name }),
        ResolvedPlayable::ListEpisodes { name } => json!({ "name": name }),
        ResolvedPlayable::Search(query) => json!({ "query": query }),
        ResolvedPlayable::Playback(action) => match action {
            PlaybackAction::Pause => json!({ "action": "pause" }),
            PlaybackAction::Resume => json!({ "action": "resume" }),
            PlaybackAction::ResumeProvider(target) => json!({
                "action": "resume_provider",
                "target": match target {
                    radiobox_voice::ResumeTarget::Bbc => "bbc",
                    radiobox_voice::ResumeTarget::Spotify => "spotify",
                },
            }),
            PlaybackAction::Stop => json!({ "action": "stop" }),
            PlaybackAction::Next => json!({ "action": "next" }),
            PlaybackAction::Previous => json!({ "action": "previous" }),
            PlaybackAction::Restart => json!({ "action": "restart" }),
            PlaybackAction::BackToLive => json!({ "action": "back_to_live" }),
            PlaybackAction::VolumeUp => json!({ "action": "volume_up" }),
            PlaybackAction::VolumeDown => json!({ "action": "volume_down" }),
            PlaybackAction::SeekRelative { delta_s } => {
                json!({ "action": "seek_relative", "delta_s": delta_s })
            }
            PlaybackAction::VolumeSet(level) => {
                json!({ "action": "volume_set", "level": level })
            }
        },
        ResolvedPlayable::NowPlaying => json!({}),
        ResolvedPlayable::AddToShoppingList(item) => json!({ "item": item }),
        ResolvedPlayable::StartTimer { duration_secs } => json!({ "duration_secs": duration_secs }),
        ResolvedPlayable::CancelTimer => json!({}),
        ResolvedPlayable::PauseTimer => json!({}),
        ResolvedPlayable::ResumeTimer => json!({}),
        ResolvedPlayable::ExtendTimer { delta_secs } => json!({ "delta_secs": delta_secs }),
        ResolvedPlayable::QueryTimer => json!({}),
        ResolvedPlayable::StopEverything => json!({}),
        ResolvedPlayable::WeatherQuery { horizon, location } => {
            let mut obj = serde_json::Map::new();
            obj.insert("horizon".into(), Value::String(horizon.clone()));
            if let Some(name) = location {
                obj.insert("location".into(), Value::String(name.clone()));
            }
            Value::Object(obj)
        }
        ResolvedPlayable::PlaySpotify {
            track,
            album,
            artist,
            playlist,
            show,
            genre,
            year,
            episode,
            query,
        } => {
            let mut obj = serde_json::Map::new();
            if let Some(v) = track {
                obj.insert("track".into(), Value::String(v.clone()));
            }
            if let Some(v) = album {
                obj.insert("album".into(), Value::String(v.clone()));
            }
            if let Some(v) = artist {
                obj.insert("artist".into(), Value::String(v.clone()));
            }
            if let Some(v) = playlist {
                obj.insert("playlist".into(), Value::String(v.clone()));
            }
            if let Some(v) = show {
                obj.insert("show".into(), Value::String(v.clone()));
            }
            if let Some(v) = genre {
                obj.insert("genre".into(), Value::String(v.clone()));
            }
            if let Some(v) = year {
                obj.insert("year".into(), Value::String(v.clone()));
            }
            if let Some(v) = episode {
                obj.insert("episode".into(), Value::String(v.clone()));
            }
            if let Some(v) = query {
                obj.insert("query".into(), Value::String(v.clone()));
            }
            Value::Object(obj)
        }
        ResolvedPlayable::Calculate { expression } => json!({ "expression": expression }),
        ResolvedPlayable::Convert {
            value,
            from_unit,
            to_unit,
            ingredient,
        } => {
            let mut obj = serde_json::Map::new();
            obj.insert("value".into(), serde_json::json!(value));
            obj.insert("from_unit".into(), Value::String(from_unit.clone()));
            obj.insert("to_unit".into(), Value::String(to_unit.clone()));
            if let Some(ing) = ingredient {
                obj.insert("ingredient".into(), Value::String(ing.clone()));
            }
            Value::Object(obj)
        }
        ResolvedPlayable::WasteCollectionQuery { stream } => json!({ "stream": stream }),
        ResolvedPlayable::ControlLightsZoneSet {
            zone,
            on,
            description,
        } => match description {
            Some(desc) => json!({ "zone": zone, "description": desc }),
            None => json!({ "zone": zone, "state": if *on { "on" } else { "off" } }),
        },
        ResolvedPlayable::Help { topic, subtopic } => {
            let mut obj = serde_json::Map::new();
            if let Some(t) = topic {
                obj.insert("topic".into(), Value::String(t.clone()));
            }
            if let Some(s) = subtopic {
                obj.insert("subtopic".into(), Value::String(s.clone()));
            }
            Value::Object(obj)
        }
    }
}
