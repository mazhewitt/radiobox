//! Test-only `Config` baseline, kept out of `config.rs` so the production
//! module stays under the 800-line source-size tripwire. Declared from
//! `config.rs` behind `#[cfg(any(test, feature = "test-support"))]`, so this
//! file does not exist in a production build at all.

use super::{AsrFallback, Config};
use crate::skills::PickerKind;

/// Test-only [`Config`] baseline: every field set to an inert value so a
/// test can write `Config { field_that_matters: x, ..Config::test_default() }`
/// instead of enumerating ~50 fields.
///
/// Deliberately **not** an `impl Default`: a `Default` on the production
/// config type would compile in release builds and let non-test code
/// silently pick up placeholder URLs and paths instead of failing to
/// compile. This is gated on `cfg(test)` or the `test-support` feature
/// (enabled by the crate on itself as a dev-dependency, mirroring
/// `radiobox-common`'s `test-support`), so production builds never see it.
///
/// Every value is inert: all service URLs point at closed loopback ports,
/// `dry_run` is `true`, TTS/activations/timers/picker/reclaim/forcestop are
/// all disabled, and the mutable state paths are unique per call. A test
/// that forgets an override cannot reach a real service.
impl Config {
    pub fn test_default() -> Self {
        let uniq = uuid::Uuid::new_v4();
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: true,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            whatsapp_unpaired_sentinel: std::env::temp_dir()
                .join(format!("radiobox-test-whatsapp-unpaired-{uniq}")),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir().join(format!("radiobox-test-timer-{uniq}.json")),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir().join(format!("radiobox-test-activations-{uniq}")),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir()
                .join(format!("radiobox-test-preferences-{uniq}.json")),
            skill_picker_enabled: false,
            skill_picker_kind: PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            shelly_credentials: None,
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            // Short confirm window so the auto-resume confirm/retry tests
            // (which time out on a missing `playing` event) run in ~ms, not
            // 5 s. A test that needs a specific value overrides this.
            autoresume_confirm_timeout_ms: 300,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
            subsystems: super::SubsystemConfig::test_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AsrFallback, Config};

    /// `test_default()` must stay inert: nothing in it may reach a real
    /// service or share mutable state if a test forgets an override.
    #[test]
    fn test_default_is_inert() {
        let cfg = Config::test_default();
        assert!(
            cfg.dry_run,
            "dry_run must default on so a forgotten override cannot play audio"
        );
        for (name, url) in [
            ("resolver_url", &cfg.resolver_url),
            ("tts_url", &cfg.tts_url),
            ("satellite_url", &cfg.satellite_url),
            ("asr_url", &cfg.asr_url),
            ("whatsapp_bridge_url", &cfg.whatsapp_bridge_url),
        ] {
            assert!(
                url.starts_with("http://127.0.0.1:"),
                "{name} must point at loopback, got {url}"
            );
        }
        assert!(cfg.http_listen.starts_with("127.0.0.1:"));
        assert!(!cfg.tts_enabled, "TTS must default off");
        assert!(!cfg.skill_picker_enabled, "skill picker must default off");
        assert!(
            !cfg.activations_enabled,
            "activations writer must default off"
        );
        assert!(!cfg.timers_enabled, "timers must default off");
        assert!(!cfg.reclaim_enabled, "reclaim must default off");
        assert!(!cfg.forcestop_enabled, "forcestop must default off");
        assert_eq!(cfg.asr_fallback, AsrFallback::GemmaText);
        // Mutable state paths are unique per call, so two configs in the
        // same process can never share timer/activation/preference state.
        let other = Config::test_default();
        assert_ne!(cfg.timer_state_path, other.timer_state_path);
        assert_ne!(cfg.activations_dir, other.activations_dir);
        assert_ne!(cfg.preferences_path, other.preferences_path);
    }
}
