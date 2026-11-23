//! light-control: spoken confirmations and refusals end to end. Each test
//! drives an utterance through `ControlLightsSkill::dispatch` against real
//! `ShellyZone` relays (wiremock) or a recording colour-capable zone, and
//! asserts the exact text Piper (`/speak`) is asked to say.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use http_common::{spawn_piper_capturing_text, test_config, TestServer};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::control_lights::runtime::LightsRuntime;
use radiobox_orchestrator::skills::control_lights::{
    ControlLightsSkill, LightCommand, LightZone, ShellyDevice, ShellyZone, ZoneOutcome,
};
use radiobox_orchestrator::skills::OrchestratorContext;
use radiobox_voice::skill::{Claim, Skill, Utterance};
use serde_json::Value;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Colour-capable fixture zone recording every command it receives.
struct RecordingZone {
    name: String,
    log: Arc<Mutex<Vec<LightCommand>>>,
}

#[async_trait]
impl LightZone for RecordingZone {
    fn name(&self) -> &str {
        &self.name
    }
    async fn set(&self, cmd: LightCommand) -> ZoneOutcome {
        self.log.lock().unwrap().push(cmd);
        ZoneOutcome::Ok {
            partial_failures: vec![],
        }
    }
}

fn recording_zone(name: &str) -> (Arc<dyn LightZone>, Arc<Mutex<Vec<LightCommand>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let zone = RecordingZone {
        name: name.into(),
        log: log.clone(),
    };
    (Arc::new(zone) as Arc<dyn LightZone>, log)
}

/// A Shelly zone named `kitchen` with one Gen1 relay channel per entry of
/// `channels`, all served by `shelly`.
fn shelly_kitchen(shelly: &MockServer, channels: u8) -> Arc<dyn LightZone> {
    let addr = *shelly.address();
    let devices = (0..channels)
        .map(|channel| ShellyDevice {
            ip: addr.ip(),
            channel,
            port: Some(addr.port()),
        })
        .collect();
    Arc::new(ShellyZone::new(
        "kitchen".into(),
        devices,
        Arc::new(reqwest::Client::new()),
        None,
    ))
}

/// Context + skill over `zones`, with TTS pointed at a capturing Piper stub.
async fn skill_with(
    zones: Vec<(Vec<&str>, Arc<dyn LightZone>)>,
) -> (
    OrchestratorContext,
    ControlLightsSkill,
    TestServer,
    Arc<Mutex<Vec<String>>>,
) {
    let runtime = Arc::new(
        LightsRuntime::build(
            zones
                .into_iter()
                .map(|(aliases, z)| (aliases.iter().map(|s| s.to_string()).collect(), z))
                .collect(),
        )
        .expect("runtime"),
    );
    let (piper, spoken) = spawn_piper_capturing_text().await;
    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    let state = ServerState::new_with_lights(cfg, Some(runtime.clone())).expect("state");
    (
        OrchestratorContext::new(state),
        ControlLightsSkill::new(runtime),
        piper,
        spoken,
    )
}

async fn say(ctx: &OrchestratorContext, skill: &ControlLightsSkill, text: &str) -> Value {
    skill
        .dispatch(ctx, &Utterance::text(text), Claim::empty())
        .await
        .expect("lights dispatch")
        .result
}

/// Poll (bounded) until Piper has been asked to speak; return the texts.
async fn spoken_texts(spoken: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        {
            let s = spoken.lock().unwrap();
            if !s.is_empty() {
                return s.clone();
            }
        }
        assert!(Instant::now() < deadline, "Piper never received /speak");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// spec: light-control/kitchen-on
#[tokio::test]
async fn kitchen_on_speaks_kitchen_lights_on_via_piper() {
    let shelly = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/relay/0"))
        .and(query_param("turn", "on"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .expect(1)
        .mount(&shelly)
        .await;
    let (ctx, skill, _piper, spoken) =
        skill_with(vec![(vec!["kitchen"], shelly_kitchen(&shelly, 1))]).await;

    let result = say(&ctx, &skill, "turn the kitchen lights on").await;

    assert_eq!(result["success"], true);
    assert_eq!(
        spoken_texts(&spoken).await,
        vec!["kitchen lights on".to_string()]
    );
}

// spec: light-control/balcony-off-using-an-alias
#[tokio::test]
async fn balcony_off_via_alias_speaks_canonical_zone_name() {
    let (balcony, log) = recording_zone("balcony");
    let (ctx, skill, _piper, spoken) =
        skill_with(vec![(vec!["balcony", "outside"], balcony)]).await;

    let result = say(&ctx, &skill, "outside lights off").await;

    assert_eq!(result["success"], true);
    assert!(matches!(log.lock().unwrap().as_slice(), [LightCommand::Off]));
    assert_eq!(
        spoken_texts(&spoken).await,
        vec!["balcony lights off".to_string()]
    );
}

// spec: light-control/colour-command-confirmation
#[tokio::test]
async fn colour_command_via_alias_speaks_canonical_zone_and_description() {
    let (balcony, log) = recording_zone("balcony");
    let (ctx, skill, _piper, spoken) =
        skill_with(vec![(vec!["balcony", "outside"], balcony)]).await;

    let result = say(&ctx, &skill, "set the outside lights to sea green").await;

    assert_eq!(result["success"], true);
    assert!(matches!(
        log.lock().unwrap().as_slice(),
        [LightCommand::Set(_)]
    ));
    assert_eq!(
        spoken_texts(&spoken).await,
        vec!["Setting the balcony lights to sea green.".to_string()]
    );
}

// spec: light-control/colour-command-to-a-shelly-zone-refuses-without-side-effects
#[tokio::test]
async fn colour_command_to_shelly_zone_touches_no_relay_and_speaks_refusal() {
    let shelly = MockServer::start().await;
    // Any request to the relay host would be a side effect.
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .expect(0)
        .mount(&shelly)
        .await;
    let (ctx, skill, _piper, spoken) =
        skill_with(vec![(vec!["kitchen"], shelly_kitchen(&shelly, 2))]).await;

    let result = say(&ctx, &skill, "set the kitchen lights to purple").await;

    assert_eq!(result["success"], false);
    assert_eq!(
        spoken_texts(&spoken).await,
        vec!["the kitchen lights can't change colour".to_string()]
    );
    assert!(
        shelly.received_requests().await.unwrap().is_empty(),
        "kitchen relays must be left untouched"
    );
}

// spec: light-control/all-kitchen-relays-unreachable
#[tokio::test]
async fn all_kitchen_relays_timing_out_speaks_not_responding() {
    let shelly = MockServer::start().await;
    // Every relay answers well after the 1500 ms per-device timeout.
    Mock::given(method("GET"))
        .and(query_param("turn", "on"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("{}")
                .set_delay(Duration::from_secs(4)),
        )
        .mount(&shelly)
        .await;
    let (ctx, skill, _piper, spoken) =
        skill_with(vec![(vec!["kitchen"], shelly_kitchen(&shelly, 2))]).await;

    let result = say(&ctx, &skill, "kitchen lights on").await;

    assert_eq!(result["success"], false);
    assert_eq!(
        spoken_texts(&spoken).await,
        vec!["kitchen lights aren't responding".to_string()]
    );
}

// spec: light-control/all-devices-in-a-zone-fail
#[tokio::test]
async fn all_devices_in_zone_erroring_or_timing_out_is_failure_and_speaks_failure() {
    let shelly = MockServer::start().await;
    for (channel, status) in [(0u8, 500u16), (1, 404)] {
        Mock::given(method("GET"))
            .and(path(format!("/relay/{channel}")))
            .respond_with(ResponseTemplate::new(status))
            .mount(&shelly)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/relay/2"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(4)))
        .mount(&shelly)
        .await;
    let (ctx, skill, _piper, spoken) =
        skill_with(vec![(vec!["kitchen"], shelly_kitchen(&shelly, 3))]).await;

    let result = say(&ctx, &skill, "kitchen lights on").await;

    assert_eq!(result["success"], false, "zone-level result is failure");
    assert_eq!(
        spoken_texts(&spoken).await,
        vec!["kitchen lights aren't responding".to_string()]
    );
}
