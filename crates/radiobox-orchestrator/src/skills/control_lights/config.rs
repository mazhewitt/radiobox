//! YAML configuration for lighting zones.
//!
//! Loaded once at startup from `RADIOBOX_LIGHTS_CONFIG_PATH` (default
//! `/var/lib/radiobox/lights.yaml`). An absent file is **not** an error —
//! the orchestrator simply has zero zones, and the `ControlLightsSkill`
//! never claims. This matches the deployment shape: hosts without
//! lighting hardware don't need to ship a lights.yaml.
//!
//! Shape:
//! ```yaml
//! zones:
//!   - name: kitchen
//!     aliases: ["the kitchen"]
//!     backend: shelly
//!     devices:
//!       - ip: 192.168.2.197
//!         channel: 0
//!       - ip: 192.168.2.38
//!         channel: 0
//!   - name: balcony
//!     aliases: [outside, "the outside lights"]
//!     backend: hue
//!     hue_name: Balcony
//! ```
//!
//! Shelly zones list explicit per-device IPs + channels; Hue zones name
//! the Bridge-side room/zone and the orchestrator resolves the UUID at
//! startup (see `hue::discover_groups`).

use std::net::IpAddr;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// Top-level config object — a single `zones:` list.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LightsConfig {
    #[serde(default)]
    pub zones: Vec<ZoneConfig>,
}

/// One configured zone. Backend-specific fields live on the discriminator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoneConfig {
    /// Canonical zone name — what the orchestrator speaks back. Case is
    /// preserved as written; matching is case-insensitive.
    pub name: String,
    /// Optional spoken aliases. Case-insensitive on match; surrounding
    /// `the ` is tolerated by the regex helper, not by this list, so
    /// aliases SHOULD NOT include leading "the ".
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(flatten)]
    pub backend: BackendConfig,
}

/// The two supported backends as a tagged enum on `backend:` in YAML.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case")]
pub enum BackendConfig {
    Shelly { devices: Vec<ShellyDeviceConfig> },
    Hue { hue_name: String },
}

/// One Shelly Gen1 device (`SHSW-1` and similar — fw 1.x). Each device
/// owns N relays addressed by `channel` (zero-indexed). The deployed
/// kitchen relays both have a single relay on channel 0.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellyDeviceConfig {
    pub ip: IpAddr,
    pub channel: u8,
    /// Test seam only: lets tests point a zone at a wiremock port. Real
    /// configs omit it and the relay is addressed on port 80.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

impl LightsConfig {
    /// Load from `path` if it exists; return an empty config (no zones)
    /// when the file is missing. A malformed file is a hard error — the
    /// operator either wants zones or doesn't ship the file at all.
    pub fn load_or_empty(path: &Path) -> Result<Self> {
        if !path.exists() {
            info!(
                path = %path.display(),
                "no lights config file present — ControlLightsSkill will be inactive"
            );
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read lights config from {}", path.display()))?;
        let cfg: LightsConfig = serde_yaml::from_str(&raw)
            .with_context(|| format!("parse lights config from {}", path.display()))?;
        validate(&cfg)?;
        info!(
            path = %path.display(),
            zones = cfg.zones.len(),
            "loaded lights config"
        );
        Ok(cfg)
    }

    /// True when no zones are configured — the skill SHOULD NOT register
    /// in this case (no zone match is possible).
    pub fn is_empty(&self) -> bool {
        self.zones.is_empty()
    }

    /// All aliases for a zone, including its canonical name. Used to
    /// build the claim regex and to look up canonical-name from alias.
    pub fn aliases_for(zone: &ZoneConfig) -> Vec<String> {
        let mut all = Vec::with_capacity(zone.aliases.len() + 1);
        all.push(zone.name.clone());
        all.extend(zone.aliases.iter().cloned());
        all
    }
}

fn validate(cfg: &LightsConfig) -> Result<()> {
    // Duplicate name / alias detection — would make resolve() ambiguous.
    let mut seen = std::collections::HashSet::new();
    for zone in &cfg.zones {
        for alias in LightsConfig::aliases_for(zone) {
            let key = alias.trim().to_lowercase();
            if !seen.insert(key.clone()) {
                anyhow::bail!(
                    "lights config: alias `{}` is claimed by multiple zones",
                    alias
                );
            }
        }
        match &zone.backend {
            BackendConfig::Shelly { devices } if devices.is_empty() => {
                warn!(
                    zone = zone.name.as_str(),
                    "shelly zone has zero devices — every command will fail",
                );
            }
            BackendConfig::Hue { hue_name } if hue_name.trim().is_empty() => {
                anyhow::bail!("lights config: hue zone `{}` has empty hue_name", zone.name);
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_temp(contents: &str) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(contents.as_bytes()).unwrap();
        f
    }

    #[test]
    fn loads_mvp_kitchen_and_balcony() {
        let f = write_temp(
            r#"
zones:
  - name: kitchen
    aliases: ["the kitchen"]
    backend: shelly
    devices:
      - ip: 192.168.2.197
        channel: 0
      - ip: 192.168.2.38
        channel: 0
  - name: balcony
    aliases: [outside]
    backend: hue
    hue_name: Balcony
"#,
        );
        let cfg = LightsConfig::load_or_empty(f.path()).unwrap();
        assert_eq!(cfg.zones.len(), 2);
        match &cfg.zones[0].backend {
            BackendConfig::Shelly { devices } => assert_eq!(devices.len(), 2),
            _ => panic!("expected shelly"),
        }
        match &cfg.zones[1].backend {
            BackendConfig::Hue { hue_name } => assert_eq!(hue_name, "Balcony"),
            _ => panic!("expected hue"),
        }
    }

    #[test]
    fn absent_file_is_empty_not_error() {
        let path =
            std::env::temp_dir().join(format!("does-not-exist-{}.yaml", uuid::Uuid::new_v4()));
        let cfg = LightsConfig::load_or_empty(&path).unwrap();
        assert!(cfg.is_empty());
    }

    #[test]
    fn alias_collision_rejected() {
        let f = write_temp(
            r#"
zones:
  - name: kitchen
    aliases: [outside]
    backend: shelly
    devices: []
  - name: balcony
    aliases: [outside]
    backend: hue
    hue_name: Balcony
"#,
        );
        let err = LightsConfig::load_or_empty(f.path()).unwrap_err();
        assert!(err.to_string().to_lowercase().contains("outside"));
    }

    #[test]
    fn hue_zone_with_empty_name_rejected() {
        let f = write_temp(
            r#"
zones:
  - name: balcony
    backend: hue
    hue_name: ""
"#,
        );
        let err = LightsConfig::load_or_empty(f.path()).unwrap_err();
        assert!(err.to_string().to_lowercase().contains("hue_name"));
    }

    #[test]
    fn aliases_for_includes_canonical_name() {
        let zone = ZoneConfig {
            name: "kitchen".into(),
            aliases: vec!["the kitchen".into()],
            backend: BackendConfig::Shelly { devices: vec![] },
        };
        let all = LightsConfig::aliases_for(&zone);
        assert_eq!(all, vec!["kitchen".to_string(), "the kitchen".to_string()]);
    }
}
