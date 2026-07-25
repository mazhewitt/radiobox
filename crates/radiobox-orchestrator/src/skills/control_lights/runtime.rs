//! The constructed zone set the lights skill addresses at runtime, plus
//! the compiled alias regex built from it. Held on `ServerState` and
//! shared by the regex-claim, picker and aggregator dispatch paths.

use std::sync::Arc;

use regex::Regex;

use super::zone::LightZone;

/// The set of constructed zones the skill addresses. Built once at boot
/// from `LightsConfig` + the per-backend resolvers (Hue name discovery,
/// Shelly device list) and held on `ServerState`.
pub struct LightsRuntime {
    /// Zones in registration order. The alias regex and lookup walk this
    /// list — small N, no hashmap needed.
    pub zones: Vec<ZoneRuntime>,
    /// Compiled "lights|lamp + on|off + alias" three-condition regex. Set
    /// at construction so each claim is `is_match()` + a single split.
    pub alias_regex: Regex,
}

/// One configured zone wired to its backend implementation and its alias
/// set. Skill dispatch finds the right `LightZone` by walking these.
pub struct ZoneRuntime {
    /// All matchable aliases, lowercased and trimmed. Includes the
    /// canonical name as the first entry.
    pub aliases_lc: Vec<String>,
    pub backend: Arc<dyn LightZone>,
}

impl LightsRuntime {
    /// Find a zone by its canonical name (case-insensitive, trim). Used
    /// by the aggregator dispatch path which receives the LLM-resolved
    /// canonical name as a string. Returns `None` for unknown names so
    /// the caller can surface a clear failure rather than panicking.
    ///
    /// Matches against `backend.name()` — the single authoritative source
    /// of a zone's canonical name. (Earlier drafts compared against
    /// `aliases_lc[0]` and relied on `LightsConfig::aliases_for` putting
    /// the canonical name first; that ordering invariant is now
    /// irrelevant to lookup correctness.)
    pub fn find_by_canonical(&self, name: &str) -> Option<&ZoneRuntime> {
        let needle = name.trim().to_lowercase();
        self.zones
            .iter()
            .find(|z| z.backend.name().to_lowercase() == needle)
    }

    /// Construct from `(name, aliases, backend)` triples. Returns `None`
    /// when there are no zones so callers can avoid registering the skill.
    pub fn build(zones: Vec<(Vec<String>, Arc<dyn LightZone>)>) -> Option<Self> {
        if zones.is_empty() {
            return None;
        }
        let mut all_aliases: Vec<String> = Vec::new();
        let mut rt_zones: Vec<ZoneRuntime> = Vec::with_capacity(zones.len());
        for (aliases, backend) in zones {
            let aliases_lc: Vec<String> = aliases
                .into_iter()
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            all_aliases.extend(aliases_lc.iter().cloned());
            rt_zones.push(ZoneRuntime {
                aliases_lc,
                backend,
            });
        }
        // Sort aliases longest-first so a regex alternation matches the
        // most specific alias on overlap (e.g. "outside lights" before
        // "outside"). Then escape and join.
        all_aliases.sort_by_key(|a| std::cmp::Reverse(a.len()));
        let alts = all_aliases
            .iter()
            .map(|a| regex::escape(a))
            .collect::<Vec<_>>()
            .join("|");
        let pattern = format!(
            r"(?i)\b(lights?|lamp)\b.*\b(on|off)\b|\b(on|off)\b.*\b(lights?|lamp)\b|\b({alts})\b"
        );
        // We don't actually use this single big regex for dispatch (we
        // re-check each condition independently); the existence of the
        // compiled alternation is what's useful for early-exit shape.
        let alias_regex = Regex::new(&pattern).expect("compile lights alias regex");
        Some(Self {
            zones: rt_zones,
            alias_regex,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_common::fixture_zone;
    use super::*;

    #[tokio::test]
    async fn build_runtime_returns_none_when_no_zones() {
        let rt = LightsRuntime::build(vec![]);
        assert!(rt.is_none());
    }

    #[test]
    fn find_by_canonical_resolves_against_backend_name_not_alias_order() {
        // Pin the contract: lookup is by `backend.name()`, NOT by the
        // first element of the aliases list. This protects against a
        // YAML edit that lists aliases before the canonical name.
        let (kitchen_backend, _) = fixture_zone("kitchen");
        // Aliases list intentionally puts a non-canonical name first.
        let runtime = LightsRuntime::build(vec![(
            vec!["the kitchen".to_string(), "kitchen".to_string()],
            kitchen_backend,
        )])
        .expect("runtime");
        let found = runtime.find_by_canonical("kitchen").expect("kitchen");
        assert_eq!(found.backend.name(), "kitchen");
        assert!(runtime.find_by_canonical("the kitchen").is_none());
    }

    #[test]
    fn find_by_canonical_is_case_insensitive_and_trims() {
        let (balcony_backend, _) = fixture_zone("balcony");
        let runtime = LightsRuntime::build(vec![(vec!["balcony".to_string()], balcony_backend)])
            .expect("runtime");
        assert!(runtime.find_by_canonical("BALCONY").is_some());
        assert!(runtime.find_by_canonical("  balcony  ").is_some());
        assert!(runtime.find_by_canonical("garage").is_none());
    }
}
