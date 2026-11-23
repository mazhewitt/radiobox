//! Boot-time construction of the lights runtime: load `lights.yaml`,
//! build the per-backend zones (Shelly inline; Hue requires async bridge
//! discovery) and hand back the [`LightsRuntime`] the skill dispatches
//! against.

use std::path::Path;
use std::sync::Arc;

use tracing::warn;

use super::config::{BackendConfig, LightsConfig};
use super::hue::{self, HueAppKey, HueZone};
use super::runtime::LightsRuntime;
use super::shelly::{ShellyDevice, ShellyZone};
use super::zone::LightZone;
use crate::config::{Config, ShellyCredentials};

/// Load YAML, build per-backend zones (Shelly inline; Hue requires
/// async bridge discovery), and return the runtime ready for skill
/// registration. Returns `Ok(None)` when no zones are configured — the
/// caller should NOT register `ControlLightsSkill` in that case.
///
/// Failure modes (each surfaces an `Err` so the orchestrator refuses
/// to start with a genuinely-malformed lights setup):
/// - lights.yaml malformed
/// - Hue zone name not present on the bridge **when the bridge is reachable**
///   (a name typo with a live bridge is operator error)
/// - Same name on both a Hue room and a Hue zone (ambiguous)
/// - Hue bridge returns 4xx during discovery (revoked/invalid app_key)
///
/// Degraded (NOT fatal — boots without the affected lighting, like the
/// Spotify token mount; see the self-healing-unattended-operation epic):
/// - Hue app_key file missing/unparseable → Hue zones are skipped, other
///   backends (Shelly) still register. The fixed unattended Pi must not
///   fail to boot the whole voice surface because one optional lighting
///   credential hasn't been paired yet.
/// - Hue app_key present but the bridge is unreachable with no groups cache
///   → Hue zones register but stay inactive, the HTTP listener still binds,
///   and a background task re-attempts discovery so the zones activate when
///   the bridge returns — no operator restart.
pub async fn init_lights_runtime(config: &Config) -> anyhow::Result<Option<Arc<LightsRuntime>>> {
    init_lights_runtime_inner(
        &config.lights_config_path,
        &config.hue_app_key_path,
        &config.hue_groups_cache_path,
        config.shelly_credentials.clone(),
    )
    .await
}

/// Path-based core of [`init_lights_runtime`], split out so the degrade
/// behaviour can be exercised with temp-file fixtures without building a
/// full [`Config`].
pub(super) async fn init_lights_runtime_inner(
    lights_config_path: &Path,
    hue_app_key_path: &Path,
    hue_groups_cache_path: &Path,
    shelly_credentials: Option<ShellyCredentials>,
) -> anyhow::Result<Option<Arc<LightsRuntime>>> {
    init_lights_runtime_at(
        lights_config_path,
        hue_app_key_path,
        hue_groups_cache_path,
        shelly_credentials,
        None,
    )
    .await
}

/// [`init_lights_runtime_inner`] with an optional bridge base URL for
/// boot-time group discovery (test seam: a plain-HTTP mock bridge stands
/// in for `https://<bridge_ip>`). `None` is the production path.
pub(super) async fn init_lights_runtime_at(
    lights_config_path: &Path,
    hue_app_key_path: &Path,
    hue_groups_cache_path: &Path,
    shelly_credentials: Option<ShellyCredentials>,
    hue_base_url: Option<&str>,
) -> anyhow::Result<Option<Arc<LightsRuntime>>> {
    let cfg = LightsConfig::load_or_empty(lights_config_path)?;
    if cfg.is_empty() {
        return Ok(None);
    }

    // Shared HTTP client for Shelly LAN calls (plain HTTP, no TLS).
    let shelly_http: Arc<reqwest::Client> = Arc::new(
        reqwest::Client::builder()
            .build()
            .expect("build default reqwest client for shelly"),
    );

    // Build Hue prerequisites lazily — only when at least one Hue zone
    // is configured. A missing/unparseable app_key degrades to `None`
    // (Hue zones skipped below) rather than aborting orchestrator boot.
    let any_hue = cfg
        .zones
        .iter()
        .any(|z| matches!(&z.backend, BackendConfig::Hue { .. }));
    // `hue_state` carries the app_key, the dedicated client, and the shared
    // groups map. The map is populated when the bridge is reachable at boot
    // and stays empty (with a self-heal task running) when the bridge is
    // unreachable with no cache — Hue zones register either way and activate
    // when the map fills.
    let hue_state: Option<(HueAppKey, Arc<reqwest::Client>, hue::SharedGroups)> = if any_hue {
        match HueAppKey::load(hue_app_key_path) {
            Ok(app_key) => {
                let hue_http = hue::build_hue_client()?;
                let shared: hue::SharedGroups =
                    Arc::new(std::sync::RwLock::new(hue::HueGroupsCache::default()));
                // `?` here only propagates a FATAL discovery error (4xx auth,
                // ambiguous room/zone name, malformed response) — those abort
                // boot. A transient outage degrades instead.
                let discovery = match hue_base_url {
                    Some(base_url) => {
                        hue::build_groups_map_at(
                            &hue_http,
                            base_url,
                            &app_key.bridge_ip.to_string(),
                            &app_key.app_key,
                            hue_groups_cache_path,
                        )
                        .await
                    }
                    None => {
                        hue::build_groups_map(
                            &hue_http,
                            app_key.bridge_ip,
                            &app_key.app_key,
                            hue_groups_cache_path,
                        )
                        .await
                    }
                };
                match discovery? {
                    hue::DiscoveryOutcome::Resolved(cache) => {
                        *shared.write().expect("hue groups lock") = cache;
                    }
                    hue::DiscoveryOutcome::Degraded(reason) => {
                        warn!(
                            reason = reason.as_str(),
                            bridge = %app_key.bridge_ip,
                            "Hue bridge unreachable at boot with no cache — Hue zones registered but inactive; binding listener and scheduling periodic re-discovery (self-heal). Pair/repair with `make pair-hue` if it never recovers.",
                        );
                        hue::spawn_rediscovery(
                            hue_http.clone(),
                            app_key.bridge_ip,
                            app_key.app_key.clone(),
                            hue_groups_cache_path.to_path_buf(),
                            shared.clone(),
                        );
                    }
                }
                Some((app_key, hue_http, shared))
            }
            Err(err) => {
                warn!(
                    error = format!("{err:#}"),
                    path = %hue_app_key_path.display(),
                    "Hue app_key missing/unparseable; skipping Hue zones — lighting runs degraded (other backends unaffected). Pair with `make pair-hue` to enable Hue.",
                );
                None
            }
        }
    } else {
        None
    };

    let mut zones: Vec<(Vec<String>, Arc<dyn LightZone>)> = Vec::with_capacity(cfg.zones.len());
    for zone in &cfg.zones {
        let aliases = LightsConfig::aliases_for(zone);
        let backend: Arc<dyn LightZone> = match &zone.backend {
            BackendConfig::Shelly { devices } => {
                let devices = devices
                    .iter()
                    .map(|d| ShellyDevice {
                        ip: d.ip,
                        channel: d.channel,
                        port: d.port,
                    })
                    .collect();
                Arc::new(ShellyZone::new(
                    zone.name.clone(),
                    devices,
                    shelly_http.clone(),
                    shelly_credentials.clone(),
                ))
            }
            BackendConfig::Hue { hue_name } => {
                // Hue unavailable (app_key missing) → skip this zone so the
                // orchestrator still boots with whatever other backends work.
                let Some((app_key, hue_http, groups)) = hue_state.as_ref() else {
                    warn!(
                        zone = %zone.name,
                        "skipping Hue zone — Hue app_key unavailable",
                    );
                    continue;
                };
                // When the bridge was reachable at boot the map is populated,
                // so a configured name that isn't on the bridge is a fatal
                // misconfiguration (abort boot). When the map is empty we
                // booted degraded — DON'T validate; the zone resolves lazily
                // and self-heal will activate it.
                {
                    let guard = groups.read().expect("hue groups lock");
                    if !guard.groups.is_empty() && guard.lookup(hue_name).is_none() {
                        let actual = guard.names_in_order().join(", ");
                        anyhow::bail!(
                            "hue zone `{}` resolves to bridge name `{}` which is not present — names on the bridge: [{}]",
                            zone.name,
                            hue_name,
                            actual,
                        );
                    }
                }
                Arc::new(HueZone::new(
                    zone.name.clone(),
                    app_key.bridge_ip,
                    hue_name.clone(),
                    app_key.app_key.clone(),
                    hue_http.clone(),
                    groups.clone(),
                ))
            }
        };
        zones.push((aliases, backend));
    }

    Ok(LightsRuntime::build(zones).map(Arc::new))
}
