//! The production aggregator ships the shared schema union to Gemma as-is.
//!
//! `ServerState` assembles the aggregator from each registered skill's tool
//! family (`LlmAggregate::from_registry`), not from `default_intent_tools`.
//! These tests boot the orchestrator's own `ServerState` (lights configured,
//! so every skill family is registered), route an unclaimed turn through its
//! `skill_router`, and check that the `tools` array of the `/api/chat`
//! request that reaches the model is the shared union, full JSON, in order
//! (the lights runtime carries the representative zone roster the shared
//! lights schema is rendered with).
//! A definition added to the shared schema module therefore reaches Gemma
//! with no voice-side list to keep in step, and tools the MCP surface does
//! not handle ship too.

mod http_common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::{env_guard, spawn_server, test_config, TestServer};
use radiobox_common::skill_prompts::CONTROL_LIGHTS_REPRESENTATIVE_ZONES;
use radiobox_orchestrator::http::handled_tool_names;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::control_lights::runtime::LightsRuntime;
use radiobox_orchestrator::skills::control_lights::{LightCommand, LightZone, ZoneOutcome};
use radiobox_orchestrator::skills::{OrchestratorContext, RoutePath};
use radiobox_voice::skill::Utterance;
use serde_json::{json, Value};

struct NoopZone(&'static str);

#[async_trait]
impl LightZone for NoopZone {
    fn name(&self) -> &str {
        self.0
    }
    async fn set(&self, _cmd: LightCommand) -> ZoneOutcome {
        ZoneOutcome::Ok {
            partial_failures: vec![],
        }
    }
}

/// Ollama stub answering every `/api/chat` with a `calculate` call and
/// recording each request body.
async fn spawn_recording_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push(body);
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "content": "",
                            "tool_calls": [{"function": {
                                "name": "calculate",
                                "arguments": {"expression": "2+2", "heard_text": "blorp the wibble"}
                            }}]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(router).await, bodies)
}

fn tool_names(tools: &[Value]) -> Vec<&str> {
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("tool name"))
        .collect()
}

// spec: speech-understanding/adding-a-tool-surfaces-in-both-places-automatically
#[tokio::test]
async fn production_aggregator_turn_ships_the_shared_schema_union_to_gemma() {
    let _env = env_guard();
    let (ollama, bodies) = spawn_recording_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    // The household roster the shared lights schema is written against, so
    // the boot-built lights tool renders the same zone list.
    let runtime = Arc::new(
        LightsRuntime::build(
            CONTROL_LIGHTS_REPRESENTATIVE_ZONES
                .iter()
                .map(|zone| {
                    (
                        vec![zone.to_string()],
                        Arc::new(NoopZone(zone)) as Arc<dyn LightZone>,
                    )
                })
                .collect(),
        )
        .expect("runtime with the representative zones"),
    );
    let state = ServerState::new_with_lights(test_config(), Some(runtime)).expect("server state");
    let ctx = OrchestratorContext::new(state.clone());

    // No skill claims this, so the production router falls through to the
    // aggregator built at boot.
    let routed = state
        .skill_router
        .route(&ctx, Utterance::text("blorp the wibble"))
        .await;
    std::env::remove_var("OLLAMA_BASE_URL");
    assert_eq!(routed.route_path, RoutePath::AggregatorFallthrough);

    let shared = radiobox_common::skill_prompts::default_intent_tools();
    let requests = bodies.lock().unwrap().clone();
    let aggregator: Vec<&Value> = requests
        .iter()
        .filter(|body| body["tools"].as_array().map(Vec::len) == Some(shared.len()))
        .collect();
    assert_eq!(
        aggregator.len(),
        1,
        "one aggregator chat request carrying the full union; saw tool lists {:?}",
        requests
            .iter()
            .map(|b| b["tools"].as_array().map(|t| tool_names(t)))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        aggregator[0]["tools"],
        Value::Array(shared.clone()),
        "the tools the production aggregator sends to Gemma must be the shared \
         schema union, definitions untouched and in order"
    );

    // The MCP handled list does not filter what Gemma sees.
    let sent = tool_names(aggregator[0]["tools"].as_array().unwrap());
    let unhandled: Vec<&str> = sent
        .iter()
        .copied()
        .filter(|name| !handled_tool_names().contains(name))
        .collect();
    assert!(
        unhandled.contains(&"weather_query") && unhandled.contains(&"calculate"),
        "tools without an MCP handler must still ship to Gemma: {unhandled:?}"
    );
}
