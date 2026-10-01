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

/// Build a request to the resolver. Every resolver call goes through here so
/// the current turn's `X-Radiobox-Turn` header is never forgotten; outside a
/// turn the header is omitted.
fn resolver_request(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
) -> reqwest::RequestBuilder {
    with_turn_id_header(client.request(method, url))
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

/// Structural guard: every resolver request in this module tree is built by
/// [`resolver_request`], so none can drop the turn's `X-Radiobox-Turn`.
/// (`search.rs` is excluded: it is being deleted by
/// `.scratch/bbc-search-endpoint-missing/01`.)
#[cfg(test)]
mod resolver_request_guard {
    const SOURCES: &[(&str, &str)] = &[
        ("candidates.rs", include_str!("candidates.rs")),
        ("catalog_probe.rs", include_str!("catalog_probe.rs")),
        ("episodes.rs", include_str!("episodes.rs")),
        ("host_volume.rs", include_str!("host_volume.rs")),
        ("play.rs", include_str!("play.rs")),
        ("playback.rs", include_str!("playback.rs")),
        ("schedule.rs", include_str!("schedule.rs")),
        ("state.rs", include_str!("state.rs")),
        ("volume.rs", include_str!("volume.rs")),
        ("zone.rs", include_str!("zone.rs")),
    ];

    #[test]
    fn no_resolver_call_bypasses_resolver_request() {
        for (file, src) in SOURCES {
            let compact: String = src.split_whitespace().collect();
            for bare in [
                "client.get(",
                "client.post(",
                "client.put(",
                "client.delete(",
                "client.request(",
            ] {
                assert!(
                    !compact.contains(bare),
                    "{file} builds a bare `{bare}` — use `resolver_request` so the turn header is applied"
                );
            }
        }
    }
}
