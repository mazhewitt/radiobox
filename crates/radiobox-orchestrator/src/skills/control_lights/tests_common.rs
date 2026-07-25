//! Shared fixtures for the control_lights unit tests. Moved here verbatim
//! from the single-file skill's `mod tests` so the matching, runtime,
//! dispatch and schema tests can all build the same shapes.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

use super::runtime::LightsRuntime;
use super::{LightCommand, LightZone, ZoneOutcome};
use crate::config::{AsrFallback, Config};
use crate::server::ServerState;
use crate::skills::{OrchestratorContext, PickerKind};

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
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: true,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::env::temp_dir().join(format!(
            "radiobox-lights-test-{}.json",
            uuid::Uuid::new_v4()
        )),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-lights-test-act-{}", uuid::Uuid::new_v4())),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-lights-test-prefs-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-lights-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-lights-test-no-token.json"),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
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
