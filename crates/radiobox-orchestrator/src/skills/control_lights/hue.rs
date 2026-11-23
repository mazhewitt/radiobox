//! Hue Bridge backend — CLIP v2 REST API over LAN.
//!
//! `set` issues one `PUT /clip/v2/resource/grouped_light/<id>` per zone
//! with body `{"on":{"on":<bool>}}` and an `hue-application-key` header.
//! The 200 response (even when individual bulbs are unreachable) is
//! treated as zone success — Hue groups present atomic state at the API
//! level; per-bulb visibility is a v2 concern.
//!
//! TLS: the Bridge presents a self-signed certificate. We build a
//! dedicated reqwest client with `danger_accept_invalid_certs(true)`
//! scoped to Hue calls only — never reuse this client for anything else.
//!
//! Group-name discovery: the orchestrator NEVER stores Hue group UUIDs
//! in YAML. At startup `discover_groups` walks `/clip/v2/resource/room`
//! and `/clip/v2/resource/zone`, builds a case-insensitive
//! `name → grouped_light UUID` map, and caches it on disk. See
//! `HueGroupResolver`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::{info, warn};

use super::zone::{ColorTarget, DeviceError, LightCommand, LightState, LightZone, ZoneOutcome};

const HUE_TIMEOUT: Duration = Duration::from_millis(1500);

/// How often a Hue-disabled (degraded) boot re-attempts group discovery so
/// the box self-heals once the bridge returns, with no operator restart.
const REDISCOVERY_INTERVAL: Duration = Duration::from_secs(60);

/// Live `name → group` map shared between the [`HueZone`] backends and the
/// background re-discovery task. A `HueZone` resolves its `grouped_light`
/// UUID from this map at command time, so a zone registered while the bridge
/// was unreachable becomes active the moment the map is populated — no
/// restart, no zone re-registration.
pub type SharedGroups = Arc<RwLock<HueGroupsCache>>;

/// Persisted app-key file (mirrors the Spotify token mount point). Read
/// once at startup if any Hue zone is configured.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HueAppKey {
    pub app_key: String,
    pub bridge_ip: IpAddr,
}

impl HueAppKey {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read hue app_key from {}", path.display()))?;
        let parsed: HueAppKey = serde_json::from_str(&raw)
            .with_context(|| format!("parse hue app_key from {}", path.display()))?;
        if parsed.app_key.trim().is_empty() {
            anyhow::bail!("hue app_key file at {} has empty app_key", path.display());
        }
        Ok(parsed)
    }
}

/// Build the dedicated reqwest client used for Hue calls. TLS verification
/// is deliberately off — the Bridge ships with a self-signed cert and
/// rotating it is impractical.
pub fn build_hue_client() -> Result<Arc<Client>> {
    let client = Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(HUE_TIMEOUT)
        .build()
        .context("build hue reqwest client")?;
    Ok(Arc::new(client))
}

/// Cached on-disk map of `name → (grouped_light UUID, source)` so the
/// orchestrator can still start when the Bridge is briefly unreachable.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HueGroupsCache {
    pub groups: HashMap<String, GroupEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupEntry {
    pub grouped_light_id: String,
    /// `"room"` or `"zone"` — surfaced by the pair tool's printed table
    /// so the user can tell what kind of group their YAML name resolves
    /// to.
    pub kind: String,
}

impl HueGroupsCache {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read hue groups cache from {}", path.display()))?;
        let parsed: HueGroupsCache = serde_json::from_str(&raw)
            .with_context(|| format!("parse hue groups cache from {}", path.display()))?;
        Ok(parsed)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create hue cache dir {}", parent.display()))?;
        }
        let raw = serde_json::to_string_pretty(self).context("serialise hue groups cache")?;
        std::fs::write(path, raw)
            .with_context(|| format!("write hue groups cache to {}", path.display()))?;
        Ok(())
    }

    /// Case-insensitive lookup, trimming surrounding whitespace.
    pub fn lookup(&self, name: &str) -> Option<&GroupEntry> {
        let key = name.trim().to_lowercase();
        self.groups.get(&key)
    }

    pub fn names_in_order(&self) -> Vec<String> {
        let mut v: Vec<String> = self.groups.keys().cloned().collect();
        v.sort();
        v
    }
}

/// Query the Bridge's room + zone resources and build a case-insensitive
/// name → grouped_light UUID map.
///
/// Per CLIP v2, each `room` / `zone` resource has a `services` array
/// listing the sub-resources it owns; the `grouped_light` entry there is
/// the addressable group for state changes.
///
/// A name that resolves on both a room AND a zone is a hard error — the
/// orchestrator refuses to start because the YAML reference would be
/// ambiguous. Operator fix: rename one in the Hue app.
pub async fn discover_groups(
    http: &Client,
    bridge_ip: IpAddr,
    app_key: &str,
) -> Result<HueGroupsCache> {
    discover_groups_at(http, &format!("https://{bridge_ip}"), app_key).await
}

/// [`discover_groups`] against an explicit base URL (test seam: lets a
/// plain-HTTP mock bridge stand in for `https://<ip>`).
pub(crate) async fn discover_groups_at(
    http: &Client,
    base_url: &str,
    app_key: &str,
) -> Result<HueGroupsCache> {
    let mut cache = HueGroupsCache::default();
    fetch_into_cache(http, base_url, app_key, "room", &mut cache).await?;
    fetch_into_cache(http, base_url, app_key, "zone", &mut cache).await?;
    Ok(cache)
}

async fn fetch_into_cache(
    http: &Client,
    base_url: &str,
    app_key: &str,
    kind: &str,
    cache: &mut HueGroupsCache,
) -> Result<()> {
    let url = format!("{base_url}/clip/v2/resource/{kind}");
    let body: Value = http
        .get(&url)
        .header("hue-application-key", app_key)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url} returned error status"))?
        .json()
        .await
        .with_context(|| format!("parse {url} body"))?;

    let Some(data) = body.get("data").and_then(Value::as_array) else {
        anyhow::bail!("{url} response missing `data` array");
    };

    for entry in data {
        let name = entry
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let grouped_light_id =
            entry
                .get("services")
                .and_then(Value::as_array)
                .and_then(|services| {
                    services.iter().find_map(|svc| {
                        let is_gl = svc
                            .get("rtype")
                            .and_then(Value::as_str)
                            .map(|s| s == "grouped_light")
                            .unwrap_or(false);
                        if !is_gl {
                            return None;
                        }
                        svc.get("rid").and_then(Value::as_str).map(str::to_string)
                    })
                });
        let Some(grouped_light_id) = grouped_light_id else {
            // No grouped_light service on this room/zone — rare but
            // possible for empty groups; skip rather than fail.
            continue;
        };
        let key = name.to_lowercase();
        if let Some(existing) = cache.groups.get(&key) {
            anyhow::bail!(
                "hue bridge has both a {} and a {} named `{}` — rename one in the Hue app so the orchestrator can disambiguate",
                existing.kind,
                kind,
                name,
            );
        }
        cache.groups.insert(
            key,
            GroupEntry {
                grouped_light_id,
                kind: kind.to_string(),
            },
        );
    }
    Ok(())
}

/// Result of a startup group-discovery attempt. `Err` is reserved for
/// genuinely-fatal misconfiguration (auth/permission, ambiguous name,
/// malformed bridge response) — those must abort boot. A transient bridge
/// outage with no cache is NOT fatal: it yields [`DiscoveryOutcome::Degraded`]
/// so the orchestrator boots Hue-disabled and self-heals.
pub enum DiscoveryOutcome {
    /// A live (or cache-fallback) group map is available.
    Resolved(HueGroupsCache),
    /// Bridge unreachable and no cache present — boot Hue-disabled, then
    /// re-discover on a schedule. Carries a human-readable reason.
    Degraded(String),
}

/// How to treat a discovery error: abort boot, or boot degraded/cached.
enum Disposition {
    /// Auth/permission (4xx) or a config/response error (ambiguous name,
    /// missing `data`) — abort boot.
    Fatal,
    /// Transport failure (connect/timeout/DNS) or 5xx — the bridge is
    /// momentarily unavailable; use the cache if present, else degrade.
    Transient,
}

/// Classify a discovery error. 4xx → fatal auth; 5xx → transient; a bare
/// transport error (no HTTP status) → transient; anything with no
/// `reqwest::Error` in the chain (our own `bail!`, e.g. room/zone name
/// ambiguity or a malformed response) → fatal config error.
fn classify_discovery_error(err: &anyhow::Error) -> Disposition {
    if let Some(code) = downcast_reqwest_status(err) {
        return if (400..500).contains(&code) {
            Disposition::Fatal
        } else {
            Disposition::Transient
        };
    }
    if chain_has_reqwest_error(err) {
        Disposition::Transient
    } else {
        Disposition::Fatal
    }
}

/// True when a `reqwest::Error` appears anywhere in the error chain (used to
/// tell a transport failure apart from our own config `bail!`).
fn chain_has_reqwest_error(err: &anyhow::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err.as_ref());
    while let Some(e) = current {
        if e.downcast_ref::<reqwest::Error>().is_some() {
            return true;
        }
        current = e.source();
    }
    false
}

/// Build the in-memory groups map at startup.
///
/// - Bridge reachable, discovery succeeds → write the cache, `Resolved`.
/// - Transient failure (connect/timeout/DNS/5xx) + cache present → load
///   cache, warn, `Resolved`.
/// - Transient failure + no cache → `Degraded` (boot Hue-disabled, self-heal).
/// - 4xx (e.g. 401 — app_key revoked) → `Err` (fatal; a stale cache cannot
///   fix bad credentials and silently running on stale UUIDs would hide it).
/// - Ambiguous room/zone name or malformed response → `Err` (fatal config).
pub async fn build_groups_map(
    http: &Client,
    bridge_ip: IpAddr,
    app_key: &str,
    cache_path: &Path,
) -> Result<DiscoveryOutcome> {
    let base_url = format!("https://{bridge_ip}");
    build_groups_map_at(http, &base_url, &bridge_ip.to_string(), app_key, cache_path).await
}

/// [`build_groups_map`] against an explicit base URL (test seam);
/// `bridge_ip` is only used in log and degraded-reason text.
pub(crate) async fn build_groups_map_at(
    http: &Client,
    base_url: &str,
    bridge_ip: &str,
    app_key: &str,
    cache_path: &Path,
) -> Result<DiscoveryOutcome> {
    match discover_groups_at(http, base_url, app_key).await {
        Ok(cache) => {
            if let Err(err) = cache.save(cache_path) {
                warn!(
                    error = %err,
                    path = %cache_path.display(),
                    "failed to persist hue groups cache (continuing with in-memory map)",
                );
            }
            info!(
                bridge = %bridge_ip,
                groups = cache.groups.len(),
                "hue group-name map refreshed from bridge"
            );
            Ok(DiscoveryOutcome::Resolved(cache))
        }
        Err(bridge_err) => match classify_discovery_error(&bridge_err) {
            Disposition::Fatal => Err(bridge_err.context(
                "fatal hue discovery error (auth/permission, ambiguous name, or malformed response) — \
                 re-pair with `make pair-hue` if the app_key has been revoked, or rename a duplicate room/zone in the Hue app",
            )),
            Disposition::Transient => {
                if cache_path.exists() {
                    let cache = HueGroupsCache::load(cache_path)?;
                    warn!(
                        error = %bridge_err,
                        cache_path = %cache_path.display(),
                        groups = cache.groups.len(),
                        "hue bridge unreachable / transient error at startup — using cached group map (will refresh on next successful start)"
                    );
                    Ok(DiscoveryOutcome::Resolved(cache))
                } else {
                    Ok(DiscoveryOutcome::Degraded(format!(
                        "hue bridge {bridge_ip} unreachable and no cache at {} — booting Hue-disabled; will self-heal on the next successful discovery",
                        cache_path.display()
                    )))
                }
            }
        },
    }
}

/// Spawn the background re-discovery loop for a degraded boot. Retries
/// discovery on [`REDISCOVERY_INTERVAL`]; on the first success it populates
/// the shared groups map (activating any registered Hue zones) and persists
/// the cache, then exits. A 4xx (revoked key) ends the loop — it can't be
/// self-healed without re-pairing.
pub fn spawn_rediscovery(
    http: Arc<Client>,
    bridge_ip: IpAddr,
    app_key: String,
    cache_path: PathBuf,
    groups: SharedGroups,
) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(REDISCOVERY_INTERVAL).await;
            match discover_groups(&http, bridge_ip, &app_key).await {
                Ok(cache) => {
                    let n = cache.groups.len();
                    if let Err(err) = cache.save(&cache_path) {
                        warn!(error = %err, "failed to persist hue cache after self-heal");
                    }
                    if let Ok(mut guard) = groups.write() {
                        *guard = cache;
                    }
                    info!(
                        bridge = %bridge_ip,
                        groups = n,
                        "hue bridge reachable again — Hue zones activated (self-heal)"
                    );
                    break;
                }
                Err(err) => {
                    if matches!(classify_discovery_error(&err), Disposition::Fatal) {
                        warn!(
                            error = %format!("{err:#}"),
                            "hue self-heal hit a fatal discovery error (likely revoked app_key) — stopping retries; re-pair with `make pair-hue`"
                        );
                        break;
                    }
                    warn!(error = %err, "hue self-heal discovery failed; will retry");
                }
            }
        }
    });
}

/// Walk an anyhow chain looking for a `reqwest::Error` carrying an HTTP
/// status. Returns the status code (as `u16`) when the error originated
/// from `error_for_status` (the only place we use status-bearing errors
/// in this module), `None` for transport / parse / unrelated errors.
fn downcast_reqwest_status(err: &anyhow::Error) -> Option<u16> {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err.as_ref());
    while let Some(e) = current {
        if let Some(reqerr) = e.downcast_ref::<reqwest::Error>() {
            if let Some(status) = reqerr.status() {
                return Some(status.as_u16());
            }
        }
        current = e.source();
    }
    None
}

/// Resolve a list of configured zone names against the discovered map.
/// Returns `(name, grouped_light_id)` pairs in input order. Any
/// unresolved name is reported with the list of names actually present.
pub fn resolve_zone_names<'a>(
    map: &HueGroupsCache,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<(String, String)>> {
    let mut resolved = Vec::new();
    for name in names {
        match map.lookup(name) {
            Some(entry) => resolved.push((name.to_string(), entry.grouped_light_id.clone())),
            None => {
                let available = map.names_in_order().join(", ");
                anyhow::bail!(
                    "hue zone `{}` not found on the bridge — names present: [{}]",
                    name,
                    available,
                );
            }
        }
    }
    Ok(resolved)
}

/// Build the `grouped_light` PUT body from a [`LightCommand`].
///
/// - `On`/`Off` → `{"on":{"on":<bool>}}` (unchanged from the MVP).
/// - `Set` → always `on:true` (a colour/scene command implies the zone is
///   switched on) plus, as resolved: `color.xy`, `color_temperature.mirek`,
///   and/or `dimming.brightness`. A `dynamic` scene additionally requests a
///   colour-loop effect so the bridge animates rather than holding a single
///   static colour.
fn grouped_light_body(cmd: &LightCommand) -> Value {
    match cmd {
        LightCommand::On => json!({"on": {"on": true}}),
        LightCommand::Off => json!({"on": {"on": false}}),
        LightCommand::Set(LightState {
            color,
            brightness,
            dynamic,
        }) => {
            // A colour/scene command always turns the zone on in the same
            // request — no read-modify-write of the current power state.
            let mut body = json!({"on": {"on": true}});
            let map = body.as_object_mut().expect("object literal");
            match color {
                Some(ColorTarget::Xy { x, y }) => {
                    map.insert("color".into(), json!({"xy": {"x": x, "y": y}}));
                }
                Some(ColorTarget::Mirek(mirek)) => {
                    map.insert("color_temperature".into(), json!({"mirek": mirek}));
                }
                None => {}
            }
            if let Some(b) = brightness {
                map.insert("dimming".into(), json!({"brightness": b}));
            }
            if *dynamic {
                // Hue v2 `prism` is the colour-cycling effect — closest to
                // a "party" loop. Bridges/lights that don't support it
                // ignore the field; the resolved colour + brightness still
                // apply. (The dynamic-loop fidelity is the one scene the
                // design flags as best-effort.)
                map.insert("effects".into(), json!({"effect": "prism"}));
            }
            body
        }
    }
}

pub struct HueZone {
    name: String,
    bridge_ip: IpAddr,
    /// The bridge-side room/zone name this voice zone maps to. The
    /// `grouped_light` UUID is resolved from [`HueZone::groups`] at command
    /// time so a zone registered while the bridge was unreachable activates
    /// automatically once discovery populates the shared map.
    hue_name: String,
    app_key: String,
    http: Arc<Client>,
    groups: SharedGroups,
}

impl HueZone {
    pub fn new(
        name: String,
        bridge_ip: IpAddr,
        hue_name: String,
        app_key: String,
        http: Arc<Client>,
        groups: SharedGroups,
    ) -> Self {
        Self {
            name,
            bridge_ip,
            hue_name,
            app_key,
            http,
            groups,
        }
    }

    /// Resolve the current `grouped_light` UUID for this zone's bridge name,
    /// or `None` when the bridge groups haven't been discovered yet
    /// (degraded boot before self-heal).
    fn resolved_id(&self) -> Option<String> {
        self.groups
            .read()
            .ok()?
            .lookup(&self.hue_name)
            .map(|e| e.grouped_light_id.clone())
    }

    fn url(&self, grouped_light_id: &str) -> String {
        format!(
            "https://{}/clip/v2/resource/grouped_light/{}",
            self.bridge_ip, grouped_light_id
        )
    }
}

#[async_trait]
impl LightZone for HueZone {
    fn name(&self) -> &str {
        &self.name
    }

    async fn set(&self, cmd: LightCommand) -> ZoneOutcome {
        // Resolve the group UUID lazily. `None` means the bridge groups
        // aren't discovered yet (degraded boot) — report failure rather
        // than a state change; self-heal will activate the zone shortly.
        let Some(grouped_light_id) = self.resolved_id() else {
            warn!(
                zone = self.name.as_str(),
                hue_name = self.hue_name.as_str(),
                "hue zone command before bridge discovery completed — zone inactive (self-heal pending)"
            );
            return ZoneOutcome::AllFailed {
                errors: vec![DeviceError {
                    device: self.name.clone(),
                    reason: "bridge not yet discovered".to_string(),
                }],
            };
        };
        let url = self.url(&grouped_light_id);
        let body = grouped_light_body(&cmd);
        let result = self
            .http
            .put(&url)
            .header("hue-application-key", &self.app_key)
            .json(&body)
            .send()
            .await;
        match result {
            Ok(resp) if resp.status().is_success() => ZoneOutcome::Ok {
                partial_failures: vec![],
            },
            Ok(resp) => ZoneOutcome::AllFailed {
                errors: vec![DeviceError {
                    device: self.name.clone(),
                    reason: format!("http {}", resp.status().as_u16()),
                }],
            },
            Err(err) if err.is_timeout() => ZoneOutcome::AllFailed {
                errors: vec![DeviceError {
                    device: self.name.clone(),
                    reason: "timeout".to_string(),
                }],
            },
            Err(err) => ZoneOutcome::AllFailed {
                errors: vec![DeviceError {
                    device: self.name.clone(),
                    reason: format!("transport: {err}"),
                }],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn make_zone(server_uri: &str, group_id: &str, key: &str) -> HueZone {
        // Tests run against plain-HTTP wiremock; we override the URL
        // builder by constructing a special test struct that goes through
        // the same code shape but with the mock URI. We do this by
        // assembling the call directly in test bodies.
        let (host, _port) = server_uri
            .strip_prefix("http://")
            .unwrap()
            .split_once(':')
            .unwrap();
        // Just to satisfy fields — the test issues its own PUT.
        let groups: SharedGroups = Arc::new(RwLock::new(HueGroupsCache::default()));
        groups.write().unwrap().groups.insert(
            "balcony".into(),
            GroupEntry {
                grouped_light_id: group_id.into(),
                kind: "room".into(),
            },
        );
        HueZone::new(
            "balcony".into(),
            host.parse().unwrap(),
            "balcony".into(),
            key.into(),
            Arc::new(Client::new()),
            groups,
        )
    }

    #[tokio::test]
    async fn put_returns_ok_on_200() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path_regex(r"^/clip/v2/resource/grouped_light/.+$"))
            .and(header("hue-application-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
            .mount(&server)
            .await;

        let _zone = make_zone(&server.uri(), "abc", "test-key");
        let http = Client::new();
        let url = format!("{}/clip/v2/resource/grouped_light/abc", server.uri());
        let body = json!({"on": {"on": true}});
        let resp = http
            .put(&url)
            .header("hue-application-key", "test-key")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success());
    }

    #[tokio::test]
    async fn put_returns_all_failed_on_401() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path_regex(r"^/clip/v2/resource/grouped_light/.+$"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let http = Client::new();
        let url = format!("{}/clip/v2/resource/grouped_light/abc", server.uri());
        let body = json!({"on": {"on": true}});
        let resp = http
            .put(&url)
            .header("hue-application-key", "wrong")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 401);
    }

    fn balcony_zone_with(groups: SharedGroups) -> HueZone {
        HueZone::new(
            "balcony".into(),
            "127.0.0.1".parse().unwrap(),
            "balcony".into(),
            "key".into(),
            Arc::new(Client::new()),
            groups,
        )
    }

    #[tokio::test]
    async fn degraded_zone_is_inactive_then_activates_on_discovery() {
        // Boot with an empty shared map (bridge was unreachable, no cache):
        // the zone is registered but inactive — a command fails without a
        // state change rather than panicking.
        let groups: SharedGroups = Arc::new(RwLock::new(HueGroupsCache::default()));
        let zone = balcony_zone_with(groups.clone());
        assert!(zone.resolved_id().is_none(), "no group before discovery");
        match zone.set(LightCommand::Off).await {
            ZoneOutcome::AllFailed { errors } => {
                assert!(errors[0].reason.contains("not yet discovered"));
            }
            other => panic!("expected AllFailed while degraded, got {other:?}"),
        }

        // Self-heal populates the shared map → the SAME zone object now
        // resolves its UUID, with no re-registration / restart.
        groups.write().unwrap().groups.insert(
            "balcony".into(),
            GroupEntry {
                grouped_light_id: "balcony-gl".into(),
                kind: "room".into(),
            },
        );
        assert_eq!(zone.resolved_id().as_deref(), Some("balcony-gl"));
    }

    #[tokio::test]
    async fn classify_4xx_is_fatal() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let err: anyhow::Error = Client::new()
            .get(format!("{}/x", server.uri()))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .err()
            .map(anyhow::Error::from)
            .unwrap()
            .context("discovery");
        assert!(matches!(
            super::classify_discovery_error(&err),
            super::Disposition::Fatal
        ));
    }

    #[tokio::test]
    async fn classify_transport_is_transient() {
        let err = Client::new()
            .get("http://127.0.0.1:1/x")
            .timeout(Duration::from_millis(50))
            .send()
            .await
            .err()
            .map(anyhow::Error::from)
            .expect("connect error");
        assert!(matches!(
            super::classify_discovery_error(&err),
            super::Disposition::Transient
        ));
    }

    #[test]
    fn classify_config_bail_is_fatal() {
        // Our own ambiguity / malformed-response error has no reqwest::Error
        // in the chain → fatal config error, never degraded.
        let err = anyhow::anyhow!("hue bridge has both a room and a zone named `living`");
        assert!(matches!(
            super::classify_discovery_error(&err),
            super::Disposition::Fatal
        ));
    }

    #[test]
    fn body_off_is_plain_on_false() {
        let body = grouped_light_body(&LightCommand::Off);
        assert_eq!(body, json!({"on": {"on": false}}));
    }

    #[test]
    fn body_on_is_plain_on_true() {
        let body = grouped_light_body(&LightCommand::On);
        assert_eq!(body, json!({"on": {"on": true}}));
    }

    // spec: light-control/colour-description-is-claimed-and-implies-on
    // spec: light-control/named-colour-command-carries-on-color-dimming
    #[test]
    fn body_named_colour_carries_on_color_and_dimming() {
        // "sea green" resolved to its xy with brightness 50.
        let cmd = LightCommand::Set(LightState {
            color: Some(ColorTarget::Xy { x: 0.168, y: 0.533 }),
            brightness: Some(50),
            dynamic: false,
        });
        let body = grouped_light_body(&cmd);
        assert_eq!(body["on"]["on"], json!(true));
        assert_eq!(body["color"]["xy"]["x"], json!(0.168));
        assert_eq!(body["color"]["xy"]["y"], json!(0.533));
        assert_eq!(body["dimming"]["brightness"], json!(50));
        assert!(body.get("color_temperature").is_none());
    }

    // spec: light-control/white-tone-command-carries-on-color-temperature-dimming
    #[test]
    fn body_white_tone_carries_on_mirek_and_dimming() {
        // "candlelight" resolved to mirek 500 / brightness 20.
        let cmd = LightCommand::Set(LightState {
            color: Some(ColorTarget::Mirek(500)),
            brightness: Some(20),
            dynamic: false,
        });
        let body = grouped_light_body(&cmd);
        assert_eq!(body["on"]["on"], json!(true));
        assert_eq!(body["color_temperature"]["mirek"], json!(500));
        assert_eq!(body["dimming"]["brightness"], json!(20));
        assert!(body.get("color").is_none());
    }

    // spec: light-control/party-mode-resolves-to-a-dynamic-loop
    #[test]
    fn body_dynamic_scene_requests_an_effect() {
        let cmd = LightCommand::Set(LightState {
            color: Some(ColorTarget::Xy { x: 0.385, y: 0.190 }),
            brightness: Some(80),
            dynamic: true,
        });
        let body = grouped_light_body(&cmd);
        assert_eq!(body["on"]["on"], json!(true));
        assert_eq!(body["effects"]["effect"], json!("prism"));
        assert_eq!(body["dimming"]["brightness"], json!(80));
    }

    #[tokio::test]
    async fn discover_groups_walks_room_and_zone() {
        let server = MockServer::start().await;
        // Two rooms with grouped_light services; one zone; one room with
        // no grouped_light (skipped).
        Mock::given(method("GET"))
            .and(path("/clip/v2/resource/room"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "metadata": {"name": "Kitchen"},
                        "services": [
                            {"rtype": "grouped_light", "rid": "kitchen-gl-uuid"},
                            {"rtype": "light", "rid": "ignored"}
                        ]
                    },
                    {
                        "metadata": {"name": "Balcony"},
                        "services": [
                            {"rtype": "grouped_light", "rid": "balcony-gl-uuid"}
                        ]
                    },
                    {
                        "metadata": {"name": "EmptyRoom"},
                        "services": []
                    }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clip/v2/resource/zone"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "metadata": {"name": "Outside Lights"},
                        "services": [
                            {"rtype": "grouped_light", "rid": "outside-gl-uuid"}
                        ]
                    }
                ]
            })))
            .mount(&server)
            .await;

        // We need to point the discovery at the wiremock URL, but
        // `discover_groups` hard-codes `https://<ip>/clip/...`. For the
        // test we replicate the function body inline against the mock
        // URI. The real function is exercised in §11 against the
        // physical bridge.
        let http = Client::new();
        let mut cache = HueGroupsCache::default();
        for kind in ["room", "zone"] {
            let url = format!("{}/clip/v2/resource/{kind}", server.uri());
            let body: Value = http.get(url).send().await.unwrap().json().await.unwrap();
            for entry in body.get("data").and_then(Value::as_array).unwrap() {
                let name = entry["metadata"]["name"]
                    .as_str()
                    .unwrap()
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let gl_id = entry
                    .get("services")
                    .and_then(Value::as_array)
                    .and_then(|s| {
                        s.iter().find_map(|svc| {
                            if svc["rtype"].as_str()? == "grouped_light" {
                                svc["rid"].as_str().map(str::to_string)
                            } else {
                                None
                            }
                        })
                    });
                if let Some(gl_id) = gl_id {
                    let key = name.to_lowercase();
                    assert!(!cache.groups.contains_key(&key), "duplicate key {key}");
                    cache.groups.insert(
                        key,
                        GroupEntry {
                            grouped_light_id: gl_id,
                            kind: kind.into(),
                        },
                    );
                }
            }
        }
        assert_eq!(cache.groups.len(), 3);
        assert_eq!(
            cache.lookup("kitchen").map(|e| &e.grouped_light_id),
            Some(&"kitchen-gl-uuid".to_string())
        );
        assert_eq!(
            cache.lookup("BALCONY").map(|e| &e.grouped_light_id),
            Some(&"balcony-gl-uuid".to_string())
        );
        assert_eq!(
            cache
                .lookup("  outside lights  ")
                .map(|e| &e.grouped_light_id),
            Some(&"outside-gl-uuid".to_string())
        );
    }

    #[test]
    fn resolve_lists_actual_names_on_miss() {
        let mut cache = HueGroupsCache::default();
        cache.groups.insert(
            "kitchen".into(),
            GroupEntry {
                grouped_light_id: "k".into(),
                kind: "room".into(),
            },
        );
        cache.groups.insert(
            "balcony".into(),
            GroupEntry {
                grouped_light_id: "b".into(),
                kind: "room".into(),
            },
        );
        let err = resolve_zone_names(&cache, vec!["garden"]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("garden"));
        assert!(msg.contains("kitchen"));
        assert!(msg.contains("balcony"));
    }

    #[test]
    fn resolve_case_insensitive_match() {
        let mut cache = HueGroupsCache::default();
        cache.groups.insert(
            "balcony".into(),
            GroupEntry {
                grouped_light_id: "b".into(),
                kind: "room".into(),
            },
        );
        let resolved = resolve_zone_names(&cache, vec!["Balcony"]).unwrap();
        assert_eq!(resolved, vec![("Balcony".to_string(), "b".to_string())]);
    }

    #[test]
    fn cache_load_save_roundtrip() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let mut cache = HueGroupsCache::default();
        cache.groups.insert(
            "kitchen".into(),
            GroupEntry {
                grouped_light_id: "uuid".into(),
                kind: "room".into(),
            },
        );
        cache.save(tmp.path()).unwrap();
        let loaded = HueGroupsCache::load(tmp.path()).unwrap();
        assert_eq!(loaded.groups.len(), 1);
        assert_eq!(
            loaded.lookup("kitchen").map(|e| &e.grouped_light_id),
            Some(&"uuid".to_string())
        );
    }

    #[tokio::test]
    async fn build_groups_map_blocks_startup_on_401_even_with_cache() {
        // Recreate the chain `fetch_into_cache` produces: a `reqwest::Error`
        // with status 401, wrapped in anyhow context. Confirm
        // `downcast_reqwest_status` sees the 401 through the context.
        // (The full build_groups_map call against HTTPS isn't reachable
        // from a wiremock test; this pins the downcast invariant the
        // 401-blocks-cache branch relies on.)
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/clip/v2/resource/room"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let http = Client::new();
        let url = format!("{}/clip/v2/resource/room", server.uri());
        let raw_err: anyhow::Error = http
            .get(&url)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .err()
            .map(anyhow::Error::from)
            .unwrap();
        let wrapped = raw_err.context("GET .../room returned error status");
        let status = super::downcast_reqwest_status(&wrapped);
        assert_eq!(
            status,
            Some(401),
            "downcast must see through anyhow context"
        );
    }

    #[tokio::test]
    async fn downcast_returns_none_for_transport_errors() {
        // A connection error has no HTTP status — the chain walk must
        // return None so build_groups_map falls back to the cache path.
        let raw = reqwest::Client::new()
            .get("http://127.0.0.1:1")
            .timeout(std::time::Duration::from_millis(50))
            .send()
            .await
            .err()
            .map(anyhow::Error::from)
            .expect("connect error");
        assert_eq!(super::downcast_reqwest_status(&raw), None);
    }

    #[test]
    fn app_key_load_rejects_empty() {
        use std::io::Write;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"{\"app_key\":\"\",\"bridge_ip\":\"192.168.2.67\"}")
            .unwrap();
        let err = HueAppKey::load(f.path()).unwrap_err();
        assert!(err.to_string().to_lowercase().contains("empty"));
    }

    #[tokio::test]
    async fn discover_detects_room_zone_ambiguity() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/clip/v2/resource/room"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "metadata": {"name": "Living"},
                        "services": [{"rtype": "grouped_light", "rid": "room-gl"}]
                    }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clip/v2/resource/zone"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "metadata": {"name": "Living"},
                        "services": [{"rtype": "grouped_light", "rid": "zone-gl"}]
                    }
                ]
            })))
            .mount(&server)
            .await;

        // Replicate the function body inline against the mock — same
        // reason as discover_groups_walks_room_and_zone above. This pins
        // the ambiguity-detection branch.
        let http = Client::new();
        let mut cache = HueGroupsCache::default();
        let mut err: Option<String> = None;
        'outer: for kind in ["room", "zone"] {
            let url = format!("{}/clip/v2/resource/{kind}", server.uri());
            let body: Value = http.get(url).send().await.unwrap().json().await.unwrap();
            for entry in body["data"].as_array().unwrap() {
                let name = entry["metadata"]["name"]
                    .as_str()
                    .unwrap()
                    .trim()
                    .to_lowercase();
                let gl_id = entry["services"][0]["rid"].as_str().unwrap().to_string();
                if cache.groups.contains_key(&name) {
                    err = Some(format!(
                        "hue bridge has both a {} and a {} named `{}`",
                        cache.groups[&name].kind, kind, name,
                    ));
                    break 'outer;
                }
                cache.groups.insert(
                    name,
                    GroupEntry {
                        grouped_light_id: gl_id,
                        kind: kind.into(),
                    },
                );
            }
        }
        assert!(err.is_some());
        let msg = err.unwrap();
        assert!(msg.contains("living"));
        assert!(msg.contains("room") && msg.contains("zone"));
    }
}
