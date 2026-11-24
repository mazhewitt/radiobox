//! light-control: a Hue zone is configured but there is no app_key file at
//! `RADIOBOX_HUE_APP_KEY_PATH`. The real `run_server` still binds its HTTP
//! listener, warns naming the expected path and the pairing tool, skips the
//! Hue zone, and a Shelly zone in the same config stays registered and
//! drives its relay.
//!
//! Own binary on purpose: it installs a process-wide tracing subscriber (the
//! server's tasks run on other threads, so a thread-local default would miss
//! them) and sets `OLLAMA_BASE_URL`.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::skills::control_lights::init::init_lights_runtime;
use radiobox_orchestrator::skills::control_lights::{LightCommand, ZoneOutcome};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl Write for LogBuf {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe listener");
    let port = listener.local_addr().expect("probe listener addr").port();
    drop(listener);
    port
}

// spec: light-control/missing-app-key-file-with-hue-zones-configured
#[tokio::test(flavor = "multi_thread")]
async fn missing_app_key_with_hue_zone_boots_warns_and_keeps_shelly_controllable() {
    let logs = Arc::new(Mutex::new(Vec::new()));
    let writer = LogBuf(logs.clone());
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let shelly = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/relay/0"))
        .and(query_param("turn", "off"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .expect(1)
        .mount(&shelly)
        .await;
    let shelly_addr = *shelly.address();

    let dir = tempfile::tempdir().unwrap();
    let lights = dir.path().join("lights.yaml");
    std::fs::write(
        &lights,
        format!(
            "zones:\n\
             - name: kitchen\n  aliases: [the kitchen]\n  backend: shelly\n  devices:\n  - ip: {}\n    channel: 0\n    port: {}\n\
             - name: balcony\n  aliases: [outside]\n  backend: hue\n  hue_name: balcony\n",
            shelly_addr.ip(),
            shelly_addr.port()
        ),
    )
    .unwrap();
    let missing_app_key = dir.path().join("hue-app-key.json");
    assert!(!missing_app_key.exists());

    let mut cfg = Config::test_default();
    cfg.satellite_url = "http://127.0.0.1:1".to_string();
    cfg.asr_url = "http://127.0.0.1:1".to_string();
    cfg.subsystems.ranker_probe_initial_delay = Duration::from_secs(600);
    cfg.subsystems.ranker_probe_interval = Duration::from_secs(600);
    cfg.lights_config_path = lights;
    cfg.hue_app_key_path = missing_app_key.clone();
    cfg.hue_groups_cache_path = dir.path().join("hue-groups.json");
    cfg.timer_state_path = dir.path().join("timers.json");
    cfg.http_listen = format!("127.0.0.1:{}", free_port());

    // THEN the orchestrator starts successfully: run_server binds its listener.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
    let addr = cfg.http_listen.clone();
    let server = tokio::spawn(radiobox_orchestrator::server::run_server(cfg.clone()));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if tokio::net::TcpStream::connect(&addr).await.is_ok() {
            break;
        }
        if server.is_finished() {
            panic!("run_server exited instead of binding: {:?}", server.await);
        }
        assert!(Instant::now() < deadline, "HTTP listener never bound on {addr}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    server.abort();

    // … logging a warning that names the expected path and the pairing tool.
    let text = String::from_utf8_lossy(&logs.lock().unwrap()).to_string();
    let path_str = missing_app_key.display().to_string();
    let warn = text
        .lines()
        .find(|l| l.contains("WARN") && l.contains("Hue app_key missing") && l.contains(&path_str))
        .unwrap_or_else(|| panic!("expected a missing-app_key warning naming {path_str}; logs: {text}"));
    assert!(warn.contains("make pair-hue"), "warning points at the pairing tool: {warn}");

    // … with the Hue zone skipped, and the Shelly zone registered and controllable.
    let rt = init_lights_runtime(&cfg)
        .await
        .expect("missing app_key is not fatal")
        .expect("the Shelly zone keeps lighting registered");
    assert!(rt.find_by_canonical("balcony").is_none(), "Hue zone skipped");
    assert_eq!(rt.zones.len(), 1, "only the Shelly zone is registered");
    let kitchen = rt.find_by_canonical("kitchen").expect("Shelly zone registered");
    match kitchen.backend.set(LightCommand::Off).await {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected the Shelly zone to work, got {other:?}"),
    }
    shelly.verify().await;
}
