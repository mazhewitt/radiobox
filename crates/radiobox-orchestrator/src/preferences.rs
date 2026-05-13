//! User preferences loaded from a JSON file on disk.
//!
//! First introduced for the weather skill's default location. Schema is
//! versioned (`version: 1`) so future additions can migrate cleanly. A
//! missing or malformed file is logged and silently replaced with
//! [`Preferences::default`] — the orchestrator SHALL NOT crash on a bad
//! preferences file (same policy as the timer state file).
//!
//! Default location is Küsnacht ZH (47.31805, 8.58401) — the fixed
//! single-household deployment lives in a kitchen there. See
//! `project_deployment_single_household` in the agent's memory.
//!
//! Path is `RADIOBOX_PREFERENCES_PATH`, default
//! `/var/lib/radiobox/preferences.json`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Preferences {
    pub version: u32,
    pub weather: WeatherPrefs,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WeatherPrefs {
    pub location: Location,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Location {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: 1,
            weather: WeatherPrefs {
                location: Location {
                    name: "Küsnacht".to_string(),
                    lat: 47.31805,
                    lon: 8.58401,
                },
            },
        }
    }
}

impl Preferences {
    /// Read the preferences file at `path`. Missing file → default
    /// preferences silently (operator hasn't configured anything yet).
    /// Malformed JSON or read error → default preferences plus a warn
    /// log so the operator can find the bad file.
    pub fn load_or_default(path: &Path) -> Self {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                info!(
                    path = %path.display(),
                    "preferences file not found, using defaults"
                );
                return Self::default();
            }
            Err(e) => {
                warn!(
                    err = %e,
                    path = %path.display(),
                    "failed to read preferences file, using defaults"
                );
                return Self::default();
            }
        };
        match serde_json::from_slice::<Preferences>(&bytes) {
            Ok(prefs) => {
                info!(
                    version = prefs.version,
                    location = %prefs.weather.location.name,
                    "loaded preferences"
                );
                prefs
            }
            Err(e) => {
                warn!(
                    err = %e,
                    path = %path.display(),
                    "malformed preferences file, using defaults"
                );
                Self::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn tmp_file(dir: &TempDir, name: &str, body: &str) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn default_is_kusnacht() {
        let p = Preferences::default();
        assert_eq!(p.version, 1);
        assert_eq!(p.weather.location.name, "Küsnacht");
        assert!((p.weather.location.lat - 47.31805).abs() < 1e-6);
        assert!((p.weather.location.lon - 8.58401).abs() < 1e-6);
    }

    #[test]
    fn missing_file_yields_defaults() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("does-not-exist.json");
        assert_eq!(Preferences::load_or_default(&path), Preferences::default());
    }

    #[test]
    fn valid_file_parses() {
        let dir = TempDir::new().unwrap();
        let path = tmp_file(
            &dir,
            "prefs.json",
            r#"{
                "version": 1,
                "weather": {
                    "location": { "name": "Bern", "lat": 46.9481, "lon": 7.4474 }
                }
            }"#,
        );
        let p = Preferences::load_or_default(&path);
        assert_eq!(p.weather.location.name, "Bern");
        assert!((p.weather.location.lat - 46.9481).abs() < 1e-6);
        assert!((p.weather.location.lon - 7.4474).abs() < 1e-6);
    }

    #[test]
    fn malformed_file_yields_defaults() {
        let dir = TempDir::new().unwrap();
        let path = tmp_file(&dir, "bad.json", "{not json");
        assert_eq!(Preferences::load_or_default(&path), Preferences::default());
    }

    #[test]
    fn partial_file_yields_defaults() {
        let dir = TempDir::new().unwrap();
        let path = tmp_file(&dir, "partial.json", r#"{"version": 1}"#);
        assert_eq!(Preferences::load_or_default(&path), Preferences::default());
    }
}
