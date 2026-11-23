//! light-control: the near-miss scoped-LLM path. An utterance the regex
//! cannot resolve (a room synonym that is not a configured alias, or a
//! colour word outside the vocabulary) is not claimed by the regex, goes
//! to the scoped `/api/chat` call carrying the configured zone roster and
//! colour vocabulary, and the model's snapped/normalised slots are
//! dispatched strictly and confirmed aloud. The model is a stub that
//! records the request and answers with the mapping a real model makes.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::{
    env_guard, spawn_piper_capturing_text, spawn_server, test_config, TestServer,
};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::control_lights::colour;
use radiobox_orchestrator::skills::control_lights::intent::match_intent;
use radiobox_orchestrator::skills::control_lights::runtime::LightsRuntime;
use radiobox_orchestrator::skills::control_lights::{
    ControlLightsSkill, LightCommand, LightZone, ZoneOutcome,
};
use radiobox_orchestrator::skills::OrchestratorContext;
use radiobox_voice::skill::{Claim, Skill, Utterance};
use serde_json::{json, Value};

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

type Log = Arc<Mutex<Vec<LightCommand>>>;

fn recording_zone(name: &str) -> (Arc<dyn LightZone>, Log) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let zone = RecordingZone {
        name: name.into(),
        log: log.clone(),
    };
    (Arc::new(zone) as Arc<dyn LightZone>, log)
}

/// Ollama stub answering every `/api/chat` with one
/// `control_lights_zone_set` call, recording each request body.
async fn spawn_lights_ollama(arguments: Value) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let arguments = Arc::new(arguments);
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen.clone();
                let arguments = arguments.clone();
                async move {
                    seen.lock().unwrap().push(body);
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "control_lights_zone_set",
                                    "arguments": *arguments
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(router).await, bodies)
}

struct Fixture {
    ctx: OrchestratorContext,
    skill: ControlLightsSkill,
    runtime: Arc<LightsRuntime>,
    _piper: TestServer,
    spoken: Arc<Mutex<Vec<String>>>,
}

async fn fixture(zones: Vec<(Vec<&str>, Arc<dyn LightZone>)>) -> Fixture {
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
    Fixture {
        ctx: OrchestratorContext::new(state),
        skill: ControlLightsSkill::new(runtime.clone()),
        runtime,
        _piper: piper,
        spoken,
    }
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

/// The `control_lights_zone_set` tool schema sent in a chat request.
fn lights_tool(body: &Value) -> &Value {
    body["tools"]
        .as_array()
        .expect("chat request carries tools")
        .iter()
        .find(|t| t["function"]["name"] == "control_lights_zone_set")
        .expect("chat request offers control_lights_zone_set")
}

// spec: light-control/spoken-room-synonym-snaps-to-the-configured-zone
#[tokio::test]
async fn sitting_room_synonym_goes_to_llm_and_snaps_to_living_room() {
    let _guard = env_guard();
    let (ollama, bodies) = spawn_lights_ollama(json!({
        "zone": "living room",
        "state": "on",
        "heard_text": "turn the sitting room lights on"
    }))
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (living, living_log) = recording_zone("living room");
    let (kitchen, kitchen_log) = recording_zone("kitchen");
    let f = fixture(vec![(vec!["living room"], living), (vec!["kitchen"], kitchen)]).await;
    let utt = Utterance::text("turn the sitting room lights on");

    // THEN the regex path does not claim.
    assert!(match_intent(&f.runtime, &utt.text).is_none());
    assert!(f.skill.claim(&f.ctx, &utt).await.is_none(), "regex must not claim");

    // AND the utterance reaches the LLM path.
    let outcome = f
        .skill
        .dispatch(&f.ctx, &utt, Claim::empty())
        .await
        .expect("scoped dispatch succeeds");
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1, "exactly one scoped LLM call");

    // AND the LLM is given the configured zone names.
    let tool = lights_tool(&bodies[0]).to_string();
    assert!(tool.contains("living room"), "zone roster sent: {tool}");
    assert!(tool.contains("kitchen"), "zone roster sent: {tool}");

    // AND the on command is dispatched to the living room zone only.
    assert!(matches!(
        living_log.lock().unwrap().as_slice(),
        [LightCommand::On]
    ));
    assert!(kitchen_log.lock().unwrap().is_empty());
    assert_eq!(outcome.result["zone"], json!("living room"), "{:?}", outcome.result);

    // AND the spoken confirmation names living room.
    let spoken = spoken_texts(&f.spoken).await;
    assert_eq!(spoken, vec!["living room lights on".to_string()]);
}

// spec: light-control/common-colour-word-normalises-to-an-in-vocabulary-colour
#[tokio::test]
async fn banana_goes_to_llm_and_normalises_to_yellow() {
    let _guard = env_guard();
    let (ollama, bodies) = spawn_lights_ollama(json!({
        "zone": "balcony",
        "description": "yellow",
        "heard_text": "set the balcony lights to banana"
    }))
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (balcony, balcony_log) = recording_zone("balcony");
    let f = fixture(vec![(vec!["balcony"], balcony)]).await;
    let utt = Utterance::text("set the balcony lights to banana");

    // WHEN banana is not a vocabulary entry.
    assert!(!colour::known_vocabulary().contains(&"banana"));
    assert!(colour::resolve("banana").is_none());

    // THEN the regex path does not claim.
    assert!(match_intent(&f.runtime, &utt.text).is_none());
    assert!(f.skill.claim(&f.ctx, &utt).await.is_none(), "regex must not claim");

    // AND the utterance reaches the LLM path.
    f.skill
        .dispatch(&f.ctx, &utt, Claim::empty())
        .await
        .expect("scoped dispatch succeeds");
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1, "exactly one scoped LLM call");

    // AND the LLM is given the known colour vocabulary.
    let tool = lights_tool(&bodies[0]).to_string();
    for entry in colour::known_vocabulary() {
        assert!(tool.contains(entry), "vocabulary entry {entry} missing: {tool}");
    }

    // AND colour::resolve resolves the mapped colour deterministically.
    let expected = colour::resolve("yellow").expect("yellow resolves");
    assert_eq!(expected.canonical, "yellow");
    let log = balcony_log.lock().unwrap().clone();
    assert_eq!(log.len(), 1);
    assert_eq!(format!("{:?}", log[0]), format!("{:?}", expected.command));

    // AND the spoken confirmation names the resolved colour.
    let spoken = spoken_texts(&f.spoken).await;
    assert_eq!(spoken, vec!["Setting the balcony lights to yellow.".to_string()]);
}
