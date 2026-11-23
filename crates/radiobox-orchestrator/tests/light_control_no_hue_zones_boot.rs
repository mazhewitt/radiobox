//! light-control: with no Hue zone configured and no app_key file on disk,
//! the lights runtime boots and the Hue backend is never initialised (the
//! app_key is not even read, so no "app_key missing" degrade warning).

mod http_common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use http_common::test_config;
use radiobox_orchestrator::skills::control_lights::init::init_lights_runtime;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

// spec: light-control/no-hue-zones-no-app-key-file
#[tokio::test]
async fn shelly_only_config_without_app_key_boots_and_never_initialises_hue() {
    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let dir = tempfile::tempdir().unwrap();
    let lights = dir.path().join("lights.yaml");
    std::fs::write(
        &lights,
        r#"zones:
- name: kitchen
  aliases: [the kitchen]
  backend: shelly
  devices:
  - ip: 192.168.2.197
    channel: 0
"#,
    )
    .unwrap();
    let missing_app_key = dir.path().join("hue-app-key.json");
    let cache = dir.path().join("hue-groups.json");
    assert!(!missing_app_key.exists());

    let mut config = test_config();
    config.lights_config_path = lights;
    config.hue_app_key_path = missing_app_key;
    config.hue_groups_cache_path = cache.clone();

    let rt = init_lights_runtime(&config)
        .await
        .expect("no Hue zones and no app_key must boot")
        .expect("the Shelly zone keeps lighting registered");
    assert!(rt.find_by_canonical("kitchen").is_some());
    assert_eq!(rt.zones.len(), 1, "only the Shelly zone is registered");

    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        !text.to_lowercase().contains("hue"),
        "Hue backend must not be initialised (no app_key read, no Hue warning); logs: {text}"
    );
    assert!(!cache.exists(), "no Hue discovery ran, so no groups cache");
}
