//! Three-condition regex matching for the lights skill: a `lights`/`lamp`
//! token, a state (`on`/`off`) or a resolvable colour description, and a
//! configured zone alias. This is the no-LLM fast path behind both the
//! regex claim and the picker-routed dispatch.

use std::sync::LazyLock;

use regex::Regex;

use super::colour;
use super::runtime::{LightsRuntime, ZoneRuntime};

/// A matched lights intent — either a binary on/off command or a resolved
/// colour/white/scene command.
pub enum MatchedIntent<'a> {
    OnOff {
        zone: &'a ZoneRuntime,
        on: bool,
    },
    Colour {
        zone: &'a ZoneRuntime,
        resolved: colour::ResolvedLight,
    },
}

impl<'a> MatchedIntent<'a> {
    pub(super) fn zone(&self) -> &'a ZoneRuntime {
        match self {
            MatchedIntent::OnOff { zone, .. } | MatchedIntent::Colour { zone, .. } => zone,
        }
    }
}

/// Three-condition AND match. Returns the matched zone and the requested
/// command.
///
/// Conditions, all required:
/// 1. `\b(lights?|lamp)\b`
/// 2. Either `\b(on|off)\b` (binary) OR a `<description>` that resolves to a
///    named colour / white tone / scene (see [`colour::resolve`]). A
///    description that resolves to none of those does NOT claim.
/// 3. Any configured alias (case-insensitive, word-bounded).
///
/// Articles ("the kitchen") are tolerated implicitly by word boundaries.
pub fn match_intent<'a>(runtime: &'a LightsRuntime, text: &str) -> Option<MatchedIntent<'a>> {
    static LIGHTS_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(lights?|lamp)\b").unwrap());
    static STATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(on|off)\b").unwrap());

    if !LIGHTS_RE.is_match(text) {
        return None;
    }

    // Resolve the zone first (condition 3) — required for both command
    // shapes. Longest alias wins ("outside lights" beats "outside").
    let lc = text.to_lowercase();
    let mut candidate: Option<(&ZoneRuntime, usize)> = None;
    for zone in &runtime.zones {
        for alias in &zone.aliases_lc {
            if find_word_bounded(&lc, alias).is_some() {
                let len = alias.len();
                if candidate.map(|(_, l)| len > l).unwrap_or(true) {
                    candidate = Some((zone, len));
                }
            }
        }
    }
    let (zone, _) = candidate?;

    // Binary on/off takes precedence when present and unambiguous; a colour
    // description never overrides an explicit on/off verb. Otherwise try to
    // resolve a colour/white/scene description.
    if let Some(state_match) = STATE_RE.captures(text) {
        let on = match state_match.get(0)?.as_str().to_lowercase().as_str() {
            "on" => true,
            "off" => false,
            _ => return None,
        };
        return Some(MatchedIntent::OnOff { zone, on });
    }
    let resolved = colour::resolve(text)?;
    Some(MatchedIntent::Colour { zone, resolved })
}

/// Substring search with word boundaries — equivalent to `\bALIAS\b` but
/// cheaper for many short fixed strings than building one big alternation.
fn find_word_bounded(haystack: &str, needle: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let nlen = needle.len();
    let mut start = 0usize;
    while start + nlen <= bytes.len() {
        match haystack[start..].find(needle) {
            Some(rel) => {
                let pos = start + rel;
                let before_ok =
                    pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric() && bytes[pos - 1] != b'_';
                let after = pos + nlen;
                let after_ok = after == bytes.len()
                    || !bytes[after].is_ascii_alphanumeric() && bytes[after] != b'_';
                if before_ok && after_ok {
                    return Some(pos);
                }
                start = pos + 1;
            }
            None => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::tests_common::{fixture_zone, runtime_with};
    use super::*;

    /// Assert a match is an on/off command for `zone` with state `on`.
    fn assert_onoff(m: Option<MatchedIntent<'_>>, zone: &str, on: bool) {
        match m {
            Some(MatchedIntent::OnOff { zone: z, on: o }) => {
                assert_eq!(z.backend.name(), zone);
                assert_eq!(o, on);
            }
            other => panic!("expected OnOff({zone}, {on}), got {:?}", other.is_some()),
        }
    }

    // spec: light-control/configured-zone-is-recognised-by-its-primary-name
    // spec: skill-routing/canonical-on-phrasing-claims
    #[test]
    fn match_on_with_canonical_zone() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen", "the kitchen"], kitchen)]);
        assert_onoff(
            match_intent(&runtime, "turn the kitchen lights on"),
            "kitchen",
            true,
        );
    }

    // spec: light-control/configured-zone-is-recognised-by-an-alias
    #[test]
    fn match_off_with_alias() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        assert_onoff(
            match_intent(&runtime, "outside lights off"),
            "balcony",
            false,
        );
    }

    #[test]
    fn colour_phrasing_without_on_off_claims_as_colour() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        match match_intent(&runtime, "balcony lights purple") {
            Some(MatchedIntent::Colour { zone, resolved }) => {
                assert_eq!(zone.backend.name(), "balcony");
                assert_eq!(resolved.canonical, "purple");
            }
            _ => panic!("expected a colour match"),
        }
    }

    // spec: light-control/colour-description-is-claimed-and-implies-on
    #[test]
    fn set_to_colour_phrasing_claims_as_colour() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        match match_intent(&runtime, "set the balcony lights to sea green") {
            Some(MatchedIntent::Colour { resolved, .. }) => {
                assert_eq!(resolved.canonical, "sea green");
            }
            _ => panic!("expected a colour match"),
        }
    }

    // spec: light-control/unresolvable-description-is-not-claimed
    #[test]
    fn unresolvable_colour_does_not_claim() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        assert!(match_intent(&runtime, "set the balcony lights to banana milkshake").is_none());
    }

    // spec: skill-routing/missing-state-does-not-claim
    #[test]
    fn no_state_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "kitchen lights").is_none());
    }

    #[test]
    fn no_zone_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "turn off the lights").is_none());
    }

    #[test]
    fn no_lights_token_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "kitchen on").is_none());
    }

    // spec: skill-routing/brightness-phrasing-does-not-claim
    #[test]
    fn brightness_phrasing_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        // No "on" or "off" — "to fifty percent" is not a binary state.
        assert!(match_intent(&runtime, "kitchen lights to fifty percent").is_none());
    }

    #[test]
    fn longer_alias_wins_overlap() {
        let (balcony, _) = fixture_zone("balcony");
        let (outside, _) = fixture_zone("outside-detached");
        let runtime = runtime_with(vec![
            (vec!["balcony", "outside lights"], balcony),
            (vec!["outside"], outside),
        ]);
        let matched = match_intent(&runtime, "outside lights off").expect("should claim");
        assert_eq!(matched.zone().backend.name(), "balcony");
    }

    #[test]
    fn case_insensitive_and_article_tolerant() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen", "the kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "TURN THE KITCHEN LIGHTS ON").is_some());
        assert!(match_intent(&runtime, "Hey jarvis, the kitchen lights off").is_some());
    }

    #[test]
    fn lamp_synonym_claims() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "kitchen lamp on").is_some());
    }

    #[test]
    fn newly_configured_room_is_addressable() {
        // N-zone support: a third zone added to the runtime (e.g. `study`)
        // is voice-addressable and resolves to its canonical name.
        let (kitchen, _) = fixture_zone("kitchen");
        let (balcony, _) = fixture_zone("balcony");
        let (study, _) = fixture_zone("study");
        let runtime = runtime_with(vec![
            (vec!["kitchen"], kitchen),
            (vec!["balcony", "outside"], balcony),
            (vec!["study", "the study"], study),
        ]);
        assert_onoff(match_intent(&runtime, "study lights off"), "study", false);
        assert_onoff(
            match_intent(&runtime, "turn the study lights on"),
            "study",
            true,
        );
    }

    #[test]
    fn unknown_zone_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "turn the garage lights on").is_none());
    }
}
