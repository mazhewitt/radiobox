//! Env-sourced settings for orchestrator subsystems (A10 EQ, on-demand
//! ranking, speaker warm-up, Ollama health probe, Open-Meteo, Spotify
//! endpoints, ranker-probe cadence). Read ONCE in [`Config::from_env`]
//! instead of ad hoc `std::env::var` calls scattered through the modules
//! that consume them. Variable names, defaults and parse rules are exactly
//! what those modules read before; each owning module keeps its own parser
//! as a pure function of a lookup, so the rules stay next to their use.
//!
//! Kept out of `config.rs` so that module stays under the 800-line
//! source-size tripwire.
//!
//! [`Config::from_env`]: super::Config::from_env

use std::time::Duration;

use crate::eq::EqConfig;
use crate::ranker_backend::RankerBackend;
use crate::ranking::Thresholds;
use crate::skills::shopping_item_check::ShoppingItemCheckSettings;

/// Default Ollama origin the `/health` probe checks when `OLLAMA_BASE_URL`
/// is unset.
pub const DEFAULT_OLLAMA_BASE_URL: &str = "http://localhost:11434";

/// Env lookup seam: `Some(value)` when the variable is set.
pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Debug, Clone)]
pub struct SubsystemConfig {
    /// `RADIOBOX_A10_EQ_*` + `RADIOBOX_A10_UNREACHABLE_PLAYS`.
    pub eq: EqConfig,
    /// `RADIOBOX_RANK_HIGH_CONFIDENCE` / `_MIN_PLAUSIBLE` / `_MARGIN`.
    pub rank_thresholds: Thresholds,
    /// `RADIOBOX_ON_DEMAND_RANKING` — ranked on-demand path. Default off.
    pub on_demand_ranking: bool,
    /// `RADIOBOX_WARMUP_LEAD_IN_ENABLED`. Default off.
    pub warmup_lead_in_enabled: bool,
    /// `RADIOBOX_WARMUP_SKIP_SECS`. Default 0 (warm on every trigger).
    pub warmup_skip_secs: u64,
    /// `OLLAMA_BASE_URL`, as probed by `/health`.
    pub ollama_base_url: String,
    /// `OPEN_METEO_BASE_URL`.
    pub open_meteo_base_url: String,
    /// `OPEN_METEO_GEOCODING_BASE_URL`.
    pub open_meteo_geocoding_base_url: String,
    /// `RADIOBOX_SPOTIFY_ACCOUNTS_BASE`.
    pub spotify_accounts_base: String,
    /// `RADIOBOX_SPOTIFY_API_BASE`.
    pub spotify_api_base: String,
    /// `RADIOBOX_RANKER_PROBE_INTERVAL_SECS`.
    pub ranker_probe_interval: Duration,
    /// `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS`.
    pub ranker_probe_initial_delay: Duration,
    /// `RADIOBOX_RANKER_BACKEND` and the `RADIOBOX_KEV_*` settings. Default
    /// Gemma.
    pub ranker: RankerBackend,
    /// `RADIOBOX_SHOPPING_ITEM_CHECK` / `RADIOBOX_SHOPPING_ITEM_HOLD_BELOW`.
    /// Default off.
    pub shopping_item_check: ShoppingItemCheckSettings,
}

impl SubsystemConfig {
    /// Read every subsystem variable from the process environment.
    ///
    /// Panics on a setting that must stop the boot (see
    /// [`Self::try_from_lookup`]); `Config::from_env` uses
    /// [`Self::try_from_env`] and reports it as an error instead.
    pub fn from_env() -> Self {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// [`Self::from_env`], with a boot-stopping setting as an error.
    pub fn try_from_env() -> anyhow::Result<Self> {
        Self::try_from_lookup(&|name| std::env::var(name).ok())
    }

    /// Pure core of [`Self::from_env`]. Panics where
    /// [`Self::try_from_lookup`] errs.
    pub fn from_lookup(get: EnvLookup<'_>) -> Self {
        Self::try_from_lookup(get).expect("invalid subsystem settings")
    }

    /// Pure core of [`Self::try_from_env`]. The one boot-stopping setting is
    /// the ranker: `RADIOBOX_RANKER_BACKEND=kev` with no `RADIOBOX_KEV_URL`,
    /// or an unknown backend name (design D7).
    pub fn try_from_lookup(get: EnvLookup<'_>) -> anyhow::Result<Self> {
        let (spotify_accounts_base, spotify_api_base) = crate::spotify::resolve_bases(get);
        Ok(Self {
            eq: EqConfig::from_lookup(get),
            rank_thresholds: Thresholds::from_lookup(get),
            on_demand_ranking: crate::on_demand::ranking_enabled_from(get),
            warmup_lead_in_enabled: get("RADIOBOX_WARMUP_LEAD_IN_ENABLED")
                .map(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                })
                .unwrap_or(false),
            warmup_skip_secs: get("RADIOBOX_WARMUP_SKIP_SECS")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(0),
            ollama_base_url: get("OLLAMA_BASE_URL")
                .unwrap_or_else(|| DEFAULT_OLLAMA_BASE_URL.to_string()),
            open_meteo_base_url: get("OPEN_METEO_BASE_URL")
                .unwrap_or_else(|| crate::weather_client::DEFAULT_BASE_URL.to_string()),
            open_meteo_geocoding_base_url: get("OPEN_METEO_GEOCODING_BASE_URL")
                .unwrap_or_else(|| crate::weather_client::DEFAULT_GEOCODING_BASE_URL.to_string()),
            spotify_accounts_base,
            spotify_api_base,
            ranker_probe_interval: crate::ranker_probe::probe_interval_from(get),
            ranker_probe_initial_delay: crate::ranker_probe::probe_initial_delay_from(get),
            ranker: RankerBackend::from_lookup(get)?,
            shopping_item_check: ShoppingItemCheckSettings::from_lookup(get),
        })
    }

    /// Inert baseline for [`super::Config::test_default`]: every feature
    /// off and every service URL on a closed loopback port.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_default() -> Self {
        Self {
            eq: EqConfig::default(),
            rank_thresholds: Thresholds::default(),
            on_demand_ranking: false,
            warmup_lead_in_enabled: false,
            warmup_skip_secs: 0,
            ollama_base_url: "http://127.0.0.1:9".to_string(),
            open_meteo_base_url: "http://127.0.0.1:9".to_string(),
            open_meteo_geocoding_base_url: "http://127.0.0.1:9".to_string(),
            spotify_accounts_base: "http://127.0.0.1:9".to_string(),
            spotify_api_base: "http://127.0.0.1:9".to_string(),
            ranker_probe_interval: Duration::from_secs(900),
            ranker_probe_initial_delay: Duration::from_secs(60),
            ranker: RankerBackend::Gemma,
            shopping_item_check: ShoppingItemCheckSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ranker_backend::KevSettings;
    use std::collections::HashMap;

    fn parse(pairs: &[(&str, &str)]) -> SubsystemConfig {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        SubsystemConfig::from_lookup(&move |name| map.get(name).cloned())
    }

    /// Every moved variable at a non-default value lands in its field.
    #[test]
    fn table_every_moved_variable_is_read_into_its_field() {
        let c = parse(&[
            ("RADIOBOX_A10_EQ_ENABLED", "on"),
            ("RADIOBOX_A10_EQ_HOST", "a10.example:8080"),
            ("RADIOBOX_A10_EQ_MUSIC_PRESET", " rock "),
            ("RADIOBOX_A10_EQ_VOICE_PRESET", "Speech"),
            ("RADIOBOX_A10_EQ_TIMEOUT_MS", "750"),
            ("RADIOBOX_A10_UNREACHABLE_PLAYS", "5"),
            ("RADIOBOX_A10_GATE_NUDGE_ENABLED", "on"),
            ("RADIOBOX_RANK_HIGH_CONFIDENCE", "0.99"),
            ("RADIOBOX_RANK_MIN_PLAUSIBLE", "0.2"),
            ("RADIOBOX_RANK_MARGIN", "0.1"),
            ("RADIOBOX_ON_DEMAND_RANKING", "Yes"),
            ("RADIOBOX_WARMUP_LEAD_IN_ENABLED", "TRUE"),
            ("RADIOBOX_WARMUP_SKIP_SECS", "45"),
            ("OLLAMA_BASE_URL", "http://studio:11434"),
            ("OPEN_METEO_BASE_URL", "http://meteo.test"),
            ("OPEN_METEO_GEOCODING_BASE_URL", "http://geo.test"),
            ("RADIOBOX_SPOTIFY_ACCOUNTS_BASE", "http://acc.test"),
            ("RADIOBOX_SPOTIFY_API_BASE", "http://api.test"),
            ("RADIOBOX_RANKER_PROBE_INTERVAL_SECS", "30"),
            ("RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS", "7"),
        ]);
        assert!(c.eq.enabled);
        assert_eq!(c.eq.host, "a10.example:8080");
        // Presets are verbatim (content-aware-eq spec): no trim, no case change.
        assert_eq!(c.eq.music_preset, " rock ");
        assert_eq!(c.eq.voice_preset, "Speech");
        assert_eq!(c.eq.timeout, Duration::from_millis(750));
        assert_eq!(c.eq.unreachable_plays, 5);
        assert!(c.eq.gate_nudge_enabled);
        assert_eq!(c.rank_thresholds.high_confidence, 0.99);
        assert_eq!(c.rank_thresholds.min_plausible, 0.2);
        assert_eq!(c.rank_thresholds.margin, 0.1);
        assert!(c.on_demand_ranking);
        assert!(c.warmup_lead_in_enabled);
        assert_eq!(c.warmup_skip_secs, 45);
        assert_eq!(c.ollama_base_url, "http://studio:11434");
        assert_eq!(c.open_meteo_base_url, "http://meteo.test");
        assert_eq!(c.open_meteo_geocoding_base_url, "http://geo.test");
        assert_eq!(c.spotify_accounts_base, "http://acc.test");
        assert_eq!(c.spotify_api_base, "http://api.test");
        assert_eq!(c.ranker_probe_interval, Duration::from_secs(30));
        assert_eq!(c.ranker_probe_initial_delay, Duration::from_secs(7));
    }

    /// With nothing set, every field is its shipped literal default —
    /// asserted against literals, never against `test_default()`.
    // spec: spotify-dev-mock/production-default-targets-real-spotify
    // spec: spotify-dev-mock/production-deployment-is-unchanged
    #[test]
    fn defaults_when_every_moved_variable_is_unset() {
        let c = parse(&[]);
        assert!(!c.eq.enabled);
        assert_eq!(c.eq.host, "");
        assert_eq!(c.eq.music_preset, "Dance");
        assert_eq!(c.eq.voice_preset, "Spoken Word");
        assert_eq!(c.eq.timeout, Duration::from_millis(2000));
        assert_eq!(c.eq.unreachable_plays, 3);
        assert!(!c.eq.gate_nudge_enabled);
        assert_eq!(c.rank_thresholds.high_confidence, 0.9);
        assert_eq!(c.rank_thresholds.min_plausible, 0.4);
        assert_eq!(c.rank_thresholds.margin, 0.3);
        assert!(!c.on_demand_ranking);
        assert!(!c.warmup_lead_in_enabled);
        assert_eq!(c.warmup_skip_secs, 0);
        assert_eq!(c.ollama_base_url, "http://localhost:11434");
        assert_eq!(c.open_meteo_base_url, "https://api.open-meteo.com");
        assert_eq!(
            c.open_meteo_geocoding_base_url,
            "https://geocoding-api.open-meteo.com"
        );
        assert_eq!(c.spotify_accounts_base, "https://accounts.spotify.com");
        assert_eq!(c.spotify_api_base, "https://api.spotify.com");
        assert_eq!(c.ranker_probe_interval, Duration::from_secs(900));
        assert_eq!(c.ranker_probe_initial_delay, Duration::from_secs(60));
        assert_eq!(c.shopping_item_check, ShoppingItemCheckSettings::default());
    }

    /// Parse edge cases carried over from the per-module readers.
    #[test]
    fn malformed_values_fall_back_to_defaults() {
        let c = parse(&[
            ("RADIOBOX_A10_EQ_ENABLED", "nope"),
            ("RADIOBOX_A10_EQ_MUSIC_PRESET", "   "),
            ("RADIOBOX_A10_EQ_VOICE_PRESET", ""),
            ("RADIOBOX_A10_EQ_TIMEOUT_MS", "0"),
            ("RADIOBOX_A10_UNREACHABLE_PLAYS", "0"),
            ("RADIOBOX_RANK_HIGH_CONFIDENCE", "high"),
            ("RADIOBOX_ON_DEMAND_RANKING", "off"),
            ("RADIOBOX_WARMUP_SKIP_SECS", "soon"),
            ("RADIOBOX_SPOTIFY_API_BASE", "  "),
            ("RADIOBOX_RANKER_PROBE_INTERVAL_SECS", "0"),
            ("RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS", "15m"),
        ]);
        assert!(!c.eq.enabled);
        assert_eq!(c.eq.music_preset, "Dance");
        assert_eq!(c.eq.voice_preset, "Spoken Word");
        assert_eq!(c.eq.timeout, Duration::from_millis(2000));
        // Minimum 1 (content-aware-eq spec): 0 falls back to the default 3.
        assert_eq!(c.eq.unreachable_plays, 3);
        assert_eq!(c.rank_thresholds.high_confidence, 0.9);
        assert!(!c.on_demand_ranking);
        assert_eq!(c.warmup_skip_secs, 0);
        assert_eq!(c.spotify_api_base, "https://api.spotify.com");
        assert_eq!(c.ranker_probe_interval, Duration::from_secs(900));
        assert_eq!(c.ranker_probe_initial_delay, Duration::from_secs(60));
        let garbage = parse(&[("RADIOBOX_A10_UNREACHABLE_PLAYS", "many")]);
        assert_eq!(garbage.eq.unreachable_plays, 3);
    }

    fn try_parse(pairs: &[(&str, &str)]) -> anyhow::Result<SubsystemConfig> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        SubsystemConfig::try_from_lookup(&move |name| map.get(name).cloned())
    }

    fn kev(pairs: &[(&str, &str)]) -> KevSettings {
        let mut all = vec![
            ("RADIOBOX_RANKER_BACKEND", "kev"),
            ("RADIOBOX_KEV_URL", "http://studio:8009"),
        ];
        all.extend_from_slice(pairs);
        match parse(&all).ranker {
            RankerBackend::Kev(k) => k,
            other => panic!("expected the Kev backend, got {other:?}"),
        }
    }

    /// Unset, empty or `gemma`: today's Gemma ranker (the code default while
    /// the change lands, design "Decided 2026-11-24" item 3).
    #[test]
    fn the_ranker_backend_defaults_to_gemma() {
        assert_eq!(parse(&[]).ranker, RankerBackend::Gemma);
        assert_eq!(
            parse(&[("RADIOBOX_RANKER_BACKEND", " Gemma ")]).ranker,
            RankerBackend::Gemma
        );
        // Kev settings alone do not switch the backend.
        assert_eq!(
            parse(&[("RADIOBOX_KEV_URL", "http://studio:8009")]).ranker,
            RankerBackend::Gemma
        );
    }

    /// `kev` with a URL and nothing else: the design D7 defaults.
    #[test]
    fn the_kev_backend_has_the_design_defaults() {
        let k = kev(&[]);
        assert_eq!(k.url, "http://studio:8009");
        assert_eq!(k.timeout, Duration::from_millis(1000));
        assert_eq!(k.bands.play_at, 0.6);
        assert_eq!(k.bands.ask_at, 0.4);
        assert_eq!(k.temperature, 2.41);
    }

    #[test]
    fn every_kev_setting_is_read_into_its_field() {
        let k = kev(&[
            ("RADIOBOX_RANKER_BACKEND", " KEV "),
            ("RADIOBOX_KEV_PLAY_AT", "0.7"),
            ("RADIOBOX_KEV_ASK_AT", "0.3"),
            ("RADIOBOX_KEV_TEMPERATURE", "2.3"),
            ("RADIOBOX_KEV_TIMEOUT_MS", "1500"),
        ]);
        assert_eq!(k.timeout, Duration::from_millis(1500));
        assert_eq!(k.bands.play_at, 0.7);
        assert_eq!(k.bands.ask_at, 0.3);
        assert_eq!(k.temperature, 2.3);
    }

    /// Bad band values fall back to BOTH defaults (design D3; the warning is
    /// `RankerBands::from_lookup`'s). A bad timeout or temperature falls back to
    /// its own default.
    #[test]
    fn invalid_kev_values_fall_back_to_the_defaults() {
        for (play, ask) in [
            ("1.5", "0.4"),
            ("0.6", "-0.1"),
            ("0.3", "0.5"),
            ("high", "0.4"),
        ] {
            let k = kev(&[("RADIOBOX_KEV_PLAY_AT", play), ("RADIOBOX_KEV_ASK_AT", ask)]);
            assert_eq!(
                (k.bands.play_at, k.bands.ask_at),
                (0.6, 0.4),
                "{play}/{ask}"
            );
        }
        for bad in ["0", "-5", "soon"] {
            let k = kev(&[("RADIOBOX_KEV_TIMEOUT_MS", bad)]);
            assert_eq!(k.timeout, Duration::from_millis(1000), "{bad}");
        }
        for bad in ["0", "-1", "hot", "NaN"] {
            let k = kev(&[("RADIOBOX_KEV_TEMPERATURE", bad)]);
            assert_eq!(k.temperature, 2.41, "{bad}");
        }
    }

    /// A half-configured host fails loudly rather than ranking with nothing
    /// (design D7). So does a backend name nobody shipped.
    #[test]
    fn kev_with_no_url_is_a_startup_error() {
        for pairs in [
            vec![("RADIOBOX_RANKER_BACKEND", "kev")],
            vec![
                ("RADIOBOX_RANKER_BACKEND", "kev"),
                ("RADIOBOX_KEV_URL", "  "),
            ],
        ] {
            let err = try_parse(&pairs).expect_err("kev with no URL must not boot");
            assert!(err.to_string().contains("RADIOBOX_KEV_URL"), "{err}");
        }
        let err = try_parse(&[("RADIOBOX_RANKER_BACKEND", "llama")]).expect_err("unknown backend");
        assert!(err.to_string().contains("RADIOBOX_RANKER_BACKEND"), "{err}");
    }

    /// The boot path reports it as an error, not a panic.
    #[test]
    fn config_from_env_refuses_kev_with_no_url() {
        let _g = super::super::tests::env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:8645");
        std::env::set_var("RADIOBOX_RANKER_BACKEND", "kev");
        std::env::remove_var("RADIOBOX_KEV_URL");
        let result = super::super::Config::from_env();
        std::env::remove_var("RADIOBOX_RANKER_BACKEND");
        let err = result.err().expect("kev with no URL must stop the boot");
        assert!(err.to_string().contains("RADIOBOX_KEV_URL"), "{err}");
    }

    /// `Config::from_env` wires the subsystem block from the real process
    /// env. Uses variables no other test in this binary sets.
    #[test]
    fn config_from_env_reads_the_subsystem_block() {
        let _g = super::super::tests::env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:8645");
        std::env::set_var("RADIOBOX_A10_EQ_HOST", "from-env-a10");
        std::env::set_var("RADIOBOX_WARMUP_SKIP_SECS", "12");
        let cfg = super::super::Config::from_env().expect("config from env");
        std::env::remove_var("RADIOBOX_A10_EQ_HOST");
        std::env::remove_var("RADIOBOX_WARMUP_SKIP_SECS");
        assert_eq!(cfg.subsystems.eq.host, "from-env-a10");
        assert_eq!(cfg.subsystems.warmup_skip_secs, 12);
    }
}
