//! Lookup table from orchestrator confirmation strings to canned phrase ids
//! baked into the satellite's `sounds/canned/` manifest.
//!
//! When the orchestrator's `dispatch_confirmation` sees a string that maps here, it
//! short-circuits Piper rendering and POSTs to the satellite's
//! `/play-canned/<id>` endpoint instead. The satellite plays the pre-baked
//! WAV on its canned-ack ALSA sink in a background thread, returning 202
//! immediately so the orchestrator's parallel resolver call isn't blocked.
//!
//! Source of truth for the canned phrase ids (the right-hand side) is
//! `sounds/canned/manifest.toml`. Drift between this table and the manifest
//! is caught at test time by `tts_canned_lookup_matches_manifest`.
//!
//! Note: the orchestrator's `play_confirmation_text` produces strings like
//! `"Playing BBC Radio 4"` (no period, with the "BBC" prefix), while the
//! manifest entries are baked as `"Playing Radio 4."`. Callers see the
//! canned WAV's wording, not the lookup-table key. The wording delta is
//! intentional — the canned phrasing is shorter and was approved at bake
//! time.

use std::collections::HashMap;
use std::sync::OnceLock;

static LOOKUP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

fn build_lookup() -> HashMap<&'static str, &'static str> {
    let mut m = HashMap::new();

    // [live_radio] — every confirmation string `play_confirmation_text`
    // can produce for a `ResolvedPlayable::LiveStation(_)`.
    m.insert("Playing BBC Radio 1", "playing_radio_1");
    m.insert("Playing BBC Radio 2", "playing_radio_2");
    m.insert("Playing BBC Radio 3", "playing_radio_3");
    m.insert("Playing BBC Radio 4", "playing_radio_4");
    m.insert("Playing BBC Radio 4 Extra", "playing_radio_4_extra");
    m.insert("Playing BBC Radio 5 Live", "playing_radio_5_live");
    m.insert(
        "Playing BBC Radio 5 Live Sports Extra",
        "playing_radio_5_live_sports_extra",
    );
    m.insert("Playing BBC 6 Music", "playing_radio_6_music");
    m.insert("Playing BBC Asian Network", "playing_asian_network");
    m.insert("Playing BBC Radio 1Xtra", "playing_1xtra");

    // [playback] — the three post-action confirmations.
    m.insert("Stopped", "stopped");
    m.insert("Paused", "paused");
    m.insert("Resumed playback", "resumed");

    m
}

/// Look up the canned phrase id for a confirmation string. Returns `None`
/// when the string has no canned WAV; callers fall back to Piper.
pub fn canned_id_for(text: &str) -> Option<&'static str> {
    LOOKUP.get_or_init(build_lookup).get(text).copied()
}

/// All canned phrase ids the orchestrator may request via
/// `/play-canned/<id>`. Used by the manifest-drift test.
pub fn all_known_ids() -> Vec<&'static str> {
    LOOKUP.get_or_init(build_lookup).values().copied().collect()
}

/// Canned phrase ids dispatched directly via `satellite_client.play_canned(<id>)`
/// — i.e. NOT routed through `dispatch_confirmation` / `canned_id_for`. These
/// have no confirmation-string key so they don't belong in `LOOKUP`, but they
/// must still exist in `sounds/canned/manifest.toml` or the satellite will
/// 404 at runtime. The drift test checks each id here exists in the manifest.
pub const DIRECT_PLAY_IDS: &[&str] = &[
    // weather skill — pre-fetch interstitial (Decision 3 of weather-skill-followups).
    "weather_fetching",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_resolves_live_radio_confirmations() {
        assert_eq!(
            canned_id_for("Playing BBC Radio 4"),
            Some("playing_radio_4")
        );
        assert_eq!(
            canned_id_for("Playing BBC 6 Music"),
            Some("playing_radio_6_music")
        );
    }

    #[test]
    fn lookup_resolves_playback_confirmations() {
        assert_eq!(canned_id_for("Stopped"), Some("stopped"));
        assert_eq!(canned_id_for("Paused"), Some("paused"));
        assert_eq!(canned_id_for("Resumed playback"), Some("resumed"));
    }

    #[test]
    fn lookup_returns_none_for_unknown_strings() {
        assert!(canned_id_for("Now playing some BBC podcast").is_none());
        assert!(canned_id_for("Playing BBC World Service").is_none());
    }

    /// Build-time drift detector: every id in the lookup table must be
    /// present in `sounds/canned/manifest.toml`, and every id under
    /// `[live_radio]` and `[playback]` in the manifest must be present in
    /// the lookup table.
    // spec: spoken-response/manifest-drift-is-caught-by-a-build-time-test
    #[test]
    fn tts_canned_lookup_matches_manifest() {
        let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("sounds")
            .join("canned")
            .join("manifest.toml");
        let raw = std::fs::read_to_string(&manifest_path).unwrap_or_else(|e| {
            panic!(
                "failed to read manifest at {}: {e}",
                manifest_path.display()
            )
        });
        let parsed: toml::Value = toml::from_str(&raw).expect("manifest is valid TOML");

        let lookup_ids: std::collections::HashSet<&'static str> =
            all_known_ids().into_iter().collect();

        // 1. Every id in the lookup must exist somewhere in the manifest.
        let mut all_manifest_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        if let toml::Value::Table(sections) = &parsed {
            for entries in sections.values() {
                if let toml::Value::Table(entries) = entries {
                    for id in entries.keys() {
                        all_manifest_ids.insert(id.clone());
                    }
                }
            }
        }
        for id in &lookup_ids {
            assert!(
                all_manifest_ids.contains(*id),
                "canned_lookup id {id} missing from manifest"
            );
        }

        // 2. Every id in DIRECT_PLAY_IDS must exist in the manifest
        //    (direct play_canned calls bypass LOOKUP).
        for id in DIRECT_PLAY_IDS {
            assert!(
                all_manifest_ids.contains(*id),
                "DIRECT_PLAY_IDS id {id} missing from manifest"
            );
        }

        // 2b. Every timer / stop-everything canned id the orchestrator can
        //     request via the confirmation seam must exist in the manifest.
        //     These are keyed on the timer command, not confirmation text, so
        //     they never enter LOOKUP — the absence of THIS guard is exactly
        //     why the dead timer-ack path survived two months (issue 01).
        let timer_ids: std::collections::HashSet<String> =
            crate::timer::all_timer_canned_ids().into_iter().collect();
        for id in &timer_ids {
            assert!(
                all_manifest_ids.contains(id),
                "timer canned id {id} missing from manifest"
            );
        }

        // 2c. Reverse: every id baked under the timer manifest sections must
        //     be reachable from `all_timer_canned_ids` — a baked WAV with no
        //     emitter is dead weight and usually signals a rename drift.
        //     `i-didnt-catch-that` lives in [timers_fixed] but the orchestrator
        //     never emits it: the *satellite* plays it as the double
        //     no-speech-bail cue (wake-word-loop spec), so it is deliberately
        //     exempt here and must stay baked.
        for section in ["timers_fixed", "timers_set", "timers_added"] {
            let entries = parsed
                .get(section)
                .and_then(|v| v.as_table())
                .unwrap_or_else(|| panic!("manifest section [{section}] missing"));
            for id in entries.keys() {
                if id == "i-didnt-catch-that" {
                    continue;
                }
                assert!(
                    timer_ids.contains(id.as_str()),
                    "manifest [{section}] id {id} not emitted by all_timer_canned_ids"
                );
            }
        }

        // 3. Every id under [live_radio] and [playback] in the manifest
        //    must be in the lookup table.
        for section in ["live_radio", "playback"] {
            let entries = parsed
                .get(section)
                .and_then(|v| v.as_table())
                .unwrap_or_else(|| panic!("manifest section [{section}] missing"));
            for id in entries.keys() {
                assert!(
                    lookup_ids.contains(id.as_str()),
                    "manifest [{section}] id {id} missing from canned_lookup table"
                );
            }
        }
    }
}
