//! Preferences fallback paths for the weather skill: a missing, malformed
//! or partially-populated preferences file yields `Preferences::default()`
//! (Küsnacht + default bias list) and logs at the level the operator needs
//! to find the problem.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use radiobox_orchestrator::preferences::Preferences;
use tempfile::TempDir;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Load `path` under a thread-scoped subscriber and return the result
/// with the captured log lines.
fn load_capturing(path: &Path) -> (Preferences, Vec<String>) {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let prefs = tracing::subscriber::with_default(subscriber, || Preferences::load_or_default(path));
    let text = String::from_utf8_lossy(&capture.0.lock().unwrap()).to_string();
    (prefs, text.lines().map(str::to_string).collect())
}

fn write_file(dir: &TempDir, body: &str) -> std::path::PathBuf {
    let path = dir.path().join("preferences.json");
    std::fs::write(&path, body).unwrap();
    path
}

// spec: weather-forecast/missing-preferences-file-uses-k-snacht-defaults-and-default-bias-list
#[test]
fn missing_preferences_file_yields_kusnacht_defaults_and_logs_info() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("absent.json");

    let (prefs, lines) = load_capturing(&path);

    assert_eq!(prefs, Preferences::default());
    assert_eq!(prefs.weather.location.name, "Küsnacht");
    assert_eq!((prefs.weather.location.lat, prefs.weather.location.lon), (47.31805, 8.58401));
    assert_eq!(prefs.weather.geocode_country_bias, vec!["CH", "DE", "IT", "FR", "AT"]);
    assert!(
        lines.iter().any(|l| l.contains("INFO") && l.contains("preferences file not found")),
        "expected an INFO 'preferences file not found' line, got {lines:?}"
    );
}

// spec: weather-forecast/malformed-preferences-file-falls-back-to-defaults-with-a-warning
#[test]
fn malformed_preferences_file_falls_back_to_defaults_with_warn_naming_path_and_error() {
    let dir = TempDir::new().unwrap();
    let path = write_file(&dir, "{not json");
    let parse_err = serde_json::from_str::<Preferences>("{not json").unwrap_err().to_string();

    // Returning at all (no panic) is the "orchestrator continues to start" clause.
    let (prefs, lines) = load_capturing(&path);

    assert_eq!(prefs, Preferences::default());
    let path_str = path.display().to_string();
    assert!(
        lines.iter().any(|l| l.contains("WARN") && l.contains(&path_str) && l.contains(&parse_err)),
        "expected a WARN with path {path_str:?} and error {parse_err:?}, got {lines:?}"
    );
}

// spec: weather-forecast/partially-populated-preferences-file-falls-back-to-defaults
#[test]
fn preferences_file_missing_location_fails_deserialisation_and_falls_back_with_warn() {
    let body = r#"{"version": 1}"#;
    assert!(serde_json::from_str::<Preferences>(body).is_err(), "deserialisation must fail");
    let dir = TempDir::new().unwrap();
    let path = write_file(&dir, body);

    let (prefs, lines) = load_capturing(&path);

    assert_eq!(prefs, Preferences::default());
    let path_str = path.display().to_string();
    assert!(
        lines.iter().any(|l| l.contains("WARN") && l.contains(&path_str)),
        "expected a WARN naming {path_str:?}, got {lines:?}"
    );
}
