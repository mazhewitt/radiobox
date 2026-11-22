//! light-control: a three-relay Shelly zone where one relay errors still
//! reports success, speaks the success confirmation and warns naming the
//! failed device.
//!
//! This file holds ONE test on purpose: it installs a process-global
//! capturing tracing subscriber (see `a10_gate_nudge_turn_id.rs` for why a
//! lib-test capture is racy).

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use http_common::{spawn_piper_capturing_text, test_config};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::control_lights::dispatch::dispatch_zone;
use radiobox_orchestrator::skills::control_lights::{
    LightCommand, LightZone, ShellyDevice, ShellyZone,
};
use radiobox_orchestrator::skills::OrchestratorContext;
use radiobox_voice::skill::IntentVia;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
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

// spec: light-control/two-of-three-shelly-relays-succeed
#[tokio::test]
async fn two_of_three_shelly_relays_succeed_speaks_success_and_warns_naming_failed_device() {
    let logs = Capture::default();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .finish(),
    )
    .expect("the only subscriber in this binary");

    // One Gen1 host, three relay channels: 0 and 1 answer 200, 2 answers 500.
    let shelly = MockServer::start().await;
    for (channel, status) in [(0u8, 200u16), (1, 200), (2, 500)] {
        Mock::given(method("GET"))
            .and(path(format!("/relay/{channel}")))
            .and(query_param("turn", "on"))
            .respond_with(ResponseTemplate::new(status).set_body_string("{}"))
            .expect(1)
            .mount(&shelly)
            .await;
    }
    let addr = *shelly.address();
    let devices = (0u8..3)
        .map(|channel| ShellyDevice {
            ip: addr.ip(),
            channel,
            port: Some(addr.port()),
        })
        .collect();
    let zone: Arc<dyn LightZone> = Arc::new(ShellyZone::new(
        "kitchen".into(),
        devices,
        Arc::new(reqwest::Client::new()),
        None,
    ));

    let (piper, spoken) = spawn_piper_capturing_text().await;
    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    let ctx = OrchestratorContext::new(ServerState::new(cfg).expect("server state"));

    let outcome = dispatch_zone(&ctx, &zone, LightCommand::On, None, IntentVia::Llm).await;

    // Zone-level result is success, with the one failed device counted.
    assert_eq!(outcome.result["success"], true);
    assert_eq!(outcome.result["partial_failures"], 1);

    // The success confirmation (not the failure phrase) is spoken.
    let deadline = Instant::now() + Duration::from_secs(5);
    while spoken.lock().unwrap().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        *spoken.lock().unwrap(),
        vec!["kitchen lights on".to_string()]
    );

    // A warning names the failed device (channel 2) and not the healthy ones.
    let captured = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    let failed_label = format!("{}#2", addr.ip());
    let warn_line = captured
        .lines()
        .find(|l| l.contains("shelly partial failure within zone"))
        .unwrap_or_else(|| panic!("no partial-failure warning in logs:\n{captured}"));
    assert!(warn_line.contains("WARN"), "{warn_line}");
    assert!(warn_line.contains(&failed_label), "{warn_line}");
    assert!(warn_line.contains("http 500"), "{warn_line}");
    assert_eq!(
        captured
            .lines()
            .filter(|l| l.contains("shelly partial failure within zone"))
            .count(),
        1,
        "only the failed device is warned about"
    );
}
