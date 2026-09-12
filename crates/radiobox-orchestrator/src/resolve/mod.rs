use anyhow::Result;
use radiobox_common::span::current_turn_id;
use radiobox_common::TURN_ID_HEADER;

use crate::config::Config;

mod candidates;
mod catalog_probe;
/// Resolver response fixtures shared with the resolver's own contract test.
#[cfg(any(test, feature = "contract-fixtures"))]
pub mod contracts;
mod envelopes;
mod episodes;
mod errors;
mod host_volume;
mod play;
mod playback;
mod schedule;
mod search;
mod state;
mod volume;
mod zone;

pub use candidates::{fetch_candidates, play_chosen, resolve_chosen};
pub use catalog_probe::{catalog_match, CatalogMatch};
#[cfg(any(test, feature = "contract-fixtures"))]
pub use contracts::{contract, ContractExt};
pub use envelopes::{PlaybackEnvelope, PlaybackErrorDetails};
pub use episodes::{programme_episodes, programme_episodes_with_limit, Episode, EpisodeListing};
pub use errors::ResolverError;
pub use host_volume::{host_volume, host_volume_absolute, HostVolumeResult};
pub use play::play;
pub use playback::{pause, stop, unpause};
pub use schedule::{
    schedule, seek, seek_relative, Programme, RelativeSeekKind, RelativeSeekOutcome, Schedule,
    SeekMode, SeekOutcome,
};
pub use search::search;
pub use state::{playback_state, PlaybackSnapshot};
pub use volume::{duck, restore};
pub use zone::{get_effective_zone, set_zone, SetZoneOutcome, Zone};

fn vm_client(cfg: &Config) -> Result<reqwest::Client> {
    cfg.vm_client()
}

fn resolver_base(cfg: &Config) -> String {
    cfg.resolver_url.trim_end_matches('/').to_string()
}

fn with_turn_id_header(builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    if let Some(id) = current_turn_id() {
        builder.header(TURN_ID_HEADER, id.to_string())
    } else {
        builder
    }
}

/// Shared `Config` fixture for the wiremock tests in this module tree.
#[cfg(test)]
pub(super) mod testutil {
    use crate::config::{AsrFallback, Config};

    pub(crate) fn test_config(resolver_url: String) -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url,
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir().join(format!(
                "radiobox-resolve-test-{}.json",
                uuid::Uuid::new_v4()
            )),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir().join(format!(
                "radiobox-resolve-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-resolve-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-no-token.json",
            ),
            lights_config_path: std::path::PathBuf::from("/tmp/radiobox-resolve-test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-hue-app-key.json",
            ),
            hue_groups_cache_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-hue-groups.json",
            ),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-reclaim.request",
            ),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
        }
    }
}
