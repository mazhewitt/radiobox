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
    use crate::config::Config;

    pub(crate) fn test_config(resolver_url: String) -> Config {
        Config {
            resolver_url,
            dry_run: false,
            whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-picker-weights.json",
            ),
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
            reclaim_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-reclaim.request",
            ),
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-resolve-test-forcestop.request",
            ),
            ..Config::test_default()
        }
    }
}
