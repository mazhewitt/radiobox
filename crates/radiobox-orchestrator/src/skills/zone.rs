//! ZoneSwitchSkill — "set/put/move the speaker to the living room/kitchen"
//! (pipewire-airplay-zones, task 8). A thin keyword-routed skill: it matches a
//! tight set of speaker-zone phrasings, calls the resolver's `POST /output/zone`,
//! and speaks the outcome ("OK, playing in the living room" / "I can't reach the
//! living room speaker"). The zone state, live re-routing, and reachability all
//! live in the resolver; this skill is just voice → HTTP → spoken confirmation.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use regex::Regex;
use serde_json::{json, Value};

use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::resolve::{self, SetZoneOutcome, Zone};

// "set/put/move/switch/send the speaker/audio/music/sound to (the) <zone>".
// `play` is deliberately NOT a verb here — "play music in the kitchen" means
// "start playing", not "switch zones"; the play form is handled by PLAY_IN_RE
// below, which requires a pronoun (this/it/that) so it can't swallow a content
// noun.
static SET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:set|put|move|switch|send)\s+(?:the\s+)?(?:speaker|audio|music|sound|playback)\s+(?:to|in|on)\s+(?:the\s+)?(living\s*room|lounge|sitting\s*room|kitchen)\b",
    )
    .unwrap()
});

// "play/put/move/send this/it/that in|to|on (the) <zone>" — the pronoun is
// mandatory so a content noun ("play music …") can't match here.
static PRONOUN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:play|put|move|send)\s+(?:this|it|that)\s+(?:in|to|on)\s+(?:the\s+)?(living\s*room|lounge|sitting\s*room|kitchen)\b",
    )
    .unwrap()
});

// "switch/change (over) to (the) <zone>" — natural shorthand. Safe because a
// zone token is required (so "switch to radio 4" can't match). Added to cover
// common phrasings while the LLM-aggregator path for zone switching is deferred
// (task 8.2) — without this they'd fall through to an aggregator with no
// set_zone tool and produce a confused response (critic worth-considering #1).
static BARE_SWITCH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:switch|change)\s+(?:over\s+)?to\s+(?:the\s+)?(living\s*room|lounge|sitting\s*room|kitchen)\b",
    )
    .unwrap()
});

fn zone_from_capture(s: &str) -> Zone {
    let norm = s.to_lowercase().replace(' ', "");
    if norm == "kitchen" {
        Zone::Kitchen
    } else {
        // living room / lounge / sitting room
        Zone::LivingRoom
    }
}

/// Pure match: the target zone, if this utterance is a zone-switch command.
pub(crate) fn match_zone(text: &str) -> Option<Zone> {
    let t = text.trim();
    let caps = SET_RE
        .captures(t)
        .or_else(|| PRONOUN_RE.captures(t))
        .or_else(|| BARE_SWITCH_RE.captures(t))?;
    Some(zone_from_capture(caps.get(1)?.as_str()))
}

pub struct ZoneSwitchSkill;

impl ZoneSwitchSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ZoneSwitchSkill {
    fn default() -> Self {
        Self::new()
    }
}

// Registered before bbc/spotify so "play this in the living room" routes here
// rather than being read as a play command. Keyword-only for now:
// `picker_advertised:false` + `aggregator_order:None`. The registry enforces
// picker⟹aggregator (the ASR-degraded safety-net invariant), so advertising
// this to the classifier picker requires a `ResolvedPlayable::SetZone` variant
// threaded through the voice crate's intent model + aggregator tool dispatch —
// a cross-cutting change deferred to its own increment (task 8.2). The
// deterministic keyword claim already delivers the voice control (task 8.1).
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: None,
    before: &["bbc", "spotify"],
};

#[async_trait]
impl Skill<OrchestratorContext> for ZoneSwitchSkill {
    fn id(&self) -> &'static str {
        "speaker-zone"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "Move audio between the kitchen and living-room speakers"
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let zone = match_zone(&utt.text)?;
        Some(dispatch_zone_switch(ctx, zone, IntentVia::Regex).await)
    }
}

/// Speakable text for each outcome.
fn outcome_text(outcome: &SetZoneOutcome) -> String {
    match outcome {
        SetZoneOutcome::Switched(Zone::LivingRoom) => "OK, playing in the living room.".to_string(),
        SetZoneOutcome::Switched(Zone::Kitchen) => "OK, playing in the kitchen.".to_string(),
        // `Unreachable` only ever comes back for a living_room request — the
        // resolver only checks reachability for the RAOP zone (kitchen is a
        // local device, always reachable), so naming "living room" is correct.
        SetZoneOutcome::Unreachable => "I can't reach the living room speaker.".to_string(),
        SetZoneOutcome::Unavailable => "The speakers aren't ready right now.".to_string(),
    }
}

async fn dispatch_zone_switch(
    ctx: &OrchestratorContext,
    zone: Zone,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let outcome = resolve::set_zone(ctx.state.config.as_ref(), zone)
        .await
        .map_err(|err| crate::http::map_resolver_error_for_skill("set_zone", err.to_string()))?;

    let confirmation = outcome_text(&outcome);
    let (ok, effective) = match &outcome {
        SetZoneOutcome::Switched(z) => (true, z.as_str()),
        SetZoneOutcome::Unreachable | SetZoneOutcome::Unavailable => (false, zone.as_str()),
    };

    let mut result = json!({
        "tool": "set_zone",
        "ok": ok,
        "zone": effective,
        "requested_zone": zone.as_str(),
    });
    if let Some(tts) = dispatch_confirmation(&ctx.state, &confirmation).await {
        result["tts"] = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
    }

    Ok(SkillOutcome {
        via,
        tool: Some("set_zone".to_string()),
        result,
        confirmation: None,
        activation_args: json!({ "zone": zone.as_str() }),
        attributed_skill: Some("speaker-zone"),
        follow_up: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_set_phrasings_to_living_room() {
        for t in [
            "set the speaker to the living room",
            "put the music in the living room",
            "move the audio to the lounge",
            "switch the sound to the sitting room",
            "send the playback to living room",
            "play this in the living room",
            "play it in the lounge",
            // shorthand / pronoun forms (critic worth-considering #1)
            "switch to the living room",
            "change over to the living room",
            "put it in the living room",
            "move it to the lounge",
            "send that to the sitting room",
        ] {
            assert_eq!(match_zone(t), Some(Zone::LivingRoom), "{t}");
        }
    }

    #[test]
    fn matches_set_phrasings_to_kitchen() {
        for t in [
            "set the speaker to the kitchen",
            "move the music to the kitchen",
            "play this in the kitchen",
            "put the audio in the kitchen",
            "switch to the kitchen",
            "move it to the kitchen",
        ] {
            assert_eq!(match_zone(t), Some(Zone::Kitchen), "{t}");
        }
    }

    #[test]
    fn spoken_outcomes_cover_success_and_failure() {
        assert!(outcome_text(&SetZoneOutcome::Switched(Zone::LivingRoom)).contains("living room"));
        assert!(outcome_text(&SetZoneOutcome::Switched(Zone::Kitchen)).contains("kitchen"));
        // The unreachable path speaks the "can't reach" fallback (task 8.2/8.3).
        assert!(outcome_text(&SetZoneOutcome::Unreachable).contains("can't reach the living room"));
        assert!(!outcome_text(&SetZoneOutcome::Unavailable).is_empty());
    }

    #[test]
    fn does_not_steal_real_play_commands() {
        for t in [
            "play radio 4",
            "play desert island discs",
            "pause",
            "what's playing",
            "play something in french", // "in" but not a zone
            "set a five minute timer",
            // critic blocker #2: "play <content> in the <zone>" must NOT be read
            // as a zone switch — only "play this/it/that in the <zone>" is.
            "play music in the living room",
            "play the music in the kitchen",
            "play audio in the kitchen",
            "play sound in the living room",
            "play jazz in the kitchen",
            "switch to radio 4",   // BARE_SWITCH_RE requires a zone token
            "put it down",
            "move on",
        ] {
            assert_eq!(match_zone(t), None, "{t}");
        }
    }
}
