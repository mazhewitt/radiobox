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
mod state;
mod volume;
mod zone;

pub use candidates::{fetch_candidates, play_chosen, resolve_chosen};
pub use catalog_probe::{catalog_match, CatalogMatch, CatalogMatchSource};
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
            shelly_credentials: None,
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
/// Every `src/resolve/*.rs` is enumerated at test time, so a new module is
/// scanned automatically unless it is explicitly allowlisted below.
#[cfg(test)]
mod resolver_request_guard {
    use std::path::Path;

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/resolve");

    /// Files exempt from the scan, each with the reason.
    const ALLOWLIST: &[(&str, &str)] = &[
        (
            "mod.rs",
            "defines `resolver_request` itself and this guard's needle strings",
        ),
        ("contracts.rs", "test-only contract fixture loader; no HTTP client use"),
        ("envelopes.rs", "response envelope types; no HTTP client use"),
        ("errors.rs", "maps resolver status codes to errors; no HTTP client use"),
    ];

    fn sources() -> Vec<(String, String)> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(DIR).expect("read src/resolve") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if ALLOWLIST.iter().any(|(f, _)| *f == name) {
                continue;
            }
            let src = std::fs::read_to_string(&path).expect("read source");
            out.push((name, src));
        }
        out
    }

    #[test]
    fn allowlist_names_only_existing_files() {
        for (file, reason) in ALLOWLIST {
            assert!(!reason.is_empty(), "{file} allowlisted without a reason");
            assert!(
                Path::new(DIR).join(file).is_file(),
                "allowlisted {file} no longer exists — drop it from ALLOWLIST"
            );
        }
    }

    #[test]
    fn scans_the_known_http_modules() {
        let names: Vec<String> = sources().into_iter().map(|(n, _)| n).collect();
        for expected in ["candidates.rs", "play.rs", "playback.rs", "zone.rs"] {
            assert!(names.iter().any(|n| n == expected), "{expected} not scanned: {names:?}");
        }
    }

    #[test]
    fn no_resolver_call_bypasses_resolver_request() {
        for (file, src) in sources() {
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
