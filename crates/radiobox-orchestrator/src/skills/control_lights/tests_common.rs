//! Shared fixtures for the control_lights unit tests. Moved here verbatim
//! from the single-file skill's `mod tests` so the matching, runtime,
//! dispatch and schema tests can all build the same shapes.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

use super::runtime::LightsRuntime;
use super::{LightCommand, LightZone, ZoneOutcome};
use crate::config::Config;
use crate::server::ServerState;
use crate::skills::OrchestratorContext;

/// Fixture backend that records each `set` call. Lets unit tests
/// inspect the dispatched command without spinning up real HTTP.
struct RecordingZone {
    name: String,
    log: Arc<Mutex<Vec<LightCommand>>>,
    outcome: ZoneOutcome,
}

#[async_trait]
impl LightZone for RecordingZone {
    fn name(&self) -> &str {
        &self.name
    }
    async fn set(&self, cmd: LightCommand) -> ZoneOutcome {
        self.log.lock().unwrap().push(cmd);
        self.outcome.clone()
    }
}

pub(super) fn runtime_with(zones: Vec<(Vec<&str>, Arc<dyn LightZone>)>) -> LightsRuntime {
    LightsRuntime::build(
        zones
            .into_iter()
            .map(|(aliases, b)| (aliases.iter().map(|s| s.to_string()).collect(), b))
            .collect(),
    )
    .unwrap()
}

pub(super) fn fixture_zone(name: &str) -> (Arc<dyn LightZone>, Arc<Mutex<Vec<LightCommand>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let backend = RecordingZone {
        name: name.into(),
        log: log.clone(),
        outcome: ZoneOutcome::Ok {
            partial_failures: vec![],
        },
    };
    (Arc::new(backend) as Arc<dyn LightZone>, log)
}

/// Minimal config for a `ServerState` that can host a lights runtime.
/// TTS disabled (so the confirmation path short-circuits without a
/// Piper HTTP call) and the satellite URL points at a dead port (the
/// detached `cancel_ack` task fails silently — it is fire-and-forget).
pub(super) fn lights_test_config() -> Config {
    Config {
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-lights-test-picker-weights.json",
        ),
        spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-lights-test-no-token.json"),
        ..Config::test_default()
    }
}

pub(super) fn lights_ctx(runtime: LightsRuntime) -> OrchestratorContext {
    let state = ServerState::new_with_lights(lights_test_config(), Some(Arc::new(runtime)))
        .expect("state with lights runtime");
    OrchestratorContext::new(state)
}

pub(super) fn zone_set_cmd(zone: &str, on: bool, description: Option<&str>) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::ControlLightsZoneSet {
            zone: zone.to_string(),
            on,
            description: description.map(|s| s.to_string()),
        },
        heard_text: "set the lights".to_string(),
    }
}
