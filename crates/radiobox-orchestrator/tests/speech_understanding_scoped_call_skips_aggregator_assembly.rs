//! A scoped skill's own LLM call never uses the aggregator's assembled
//! prompt or tool list.
//!
//! Each turn below is routed by the (LLM) skill picker into one scoped
//! skill — bbc, weather, timer, shopping_list — whose `dispatch` makes its
//! scoped extraction call. The Ollama stub records every `/api/chat` body.
//! The aggregator's assembly is recognisable two ways: its system prompt
//! opens with `SHARED_HEADER` (only `LlmAggregate` uses it), and its tool
//! list is the union of every skill's tools. Neither may appear on any
//! call of a scoped turn.

mod http_common;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_common::bbc_tool_schemas::bbc_tools;
use radiobox_common::skill_prompts::{shopping_list_tools, weather_tools, SHARED_HEADER};
use radiobox_common::timer_tool_schemas::timer_tools;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// Ollama stub: a call carrying `tools` gets `tool_name(arguments)` back as
/// a native tool call; a call without `tools` (the picker, or weather's
/// prose composition) gets `picked_skill` as bare content. Every request
/// body is recorded.
async fn spawn_recording_ollama(
    picked_skill: &'static str,
    tool_name: &'static str,
    arguments: Value,
) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let recorded = bodies.clone();
    let args = Arc::new(arguments);
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let recorded = recorded.clone();
                let args = args.clone();
                async move {
                    let has_tools = body.get("tools").is_some();
                    recorded.lock().expect("bodies lock").push(body);
                    if has_tools {
                        Json(json!({
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "function": { "name": tool_name, "arguments": *args }
                                }]
                            },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    } else {
                        Json(json!({
                            "message": { "role": "assistant", "content": picked_skill },
                            "done": true,
                            "done_reason": "stop"
                        }))
                    }
                }
            }),
        );
    (spawn_server(router).await, bodies)
}

fn tool_names(tools: &[Value]) -> BTreeSet<String> {
    tools
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect()
}

fn system_prompt(body: &Value) -> String {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "system")
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Drive one picker-routed `/say` turn into `skill` and assert no recorded
/// LLM call used the aggregator's assembled prompt or tool list.
async fn assert_scoped_turn_skips_aggregator(
    skill: &'static str,
    utterance: &str,
    tool_name: &'static str,
    arguments: Value,
    own_tools: Vec<Value>,
) {
    let _guard = env_guard();
    let (ollama, bodies) = spawn_recording_ollama(skill, tool_name, arguments).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let open_meteo = spawn_open_meteo_stub().await;

    let mut cfg = test_config();
    cfg.skill_picker_enabled = true;
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    // The turn's outcome is not under test (shopping_list has no bridge
    // here and answers 400): only which LLM calls it made.
    let (_status, _json) = post_say_text(router(state), utterance).await;
    std::env::remove_var("OLLAMA_BASE_URL");

    let bodies = bodies.lock().expect("bodies lock").clone();
    let own = tool_names(&own_tools);
    let mut union = BTreeSet::new();
    for tools in [bbc_tools(), weather_tools(), timer_tools(), shopping_list_tools()] {
        union.extend(tool_names(&tools));
    }

    let scoped_calls: Vec<&Value> = bodies.iter().filter(|b| b.get("tools").is_some()).collect();
    assert_eq!(
        scoped_calls.len(),
        1,
        "{skill}: expected exactly one tool-carrying (scoped) LLM call; bodies={bodies:?}"
    );

    for body in &bodies {
        let prompt = system_prompt(body);
        assert!(
            !prompt.contains(SHARED_HEADER),
            "{skill}: an LLM call used the aggregator's assembled prompt: {prompt}"
        );
        if let Some(tools) = body["tools"].as_array() {
            let sent = tool_names(tools);
            assert_eq!(
                sent, own,
                "{skill}: scoped call must send the skill's own tools, not the aggregator's"
            );
            assert_ne!(sent, union, "{skill}: scoped call sent the aggregator's tool union");
        }
    }
}

// spec: speech-understanding/a-scoped-skill-call-does-not-invoke-the-aggregator-assembly
#[tokio::test(flavor = "multi_thread")]
async fn scoped_skill_turns_never_use_the_aggregator_prompt_or_tools() {
    assert_scoped_turn_skips_aggregator(
        "bbc",
        "mumble something gentle",
        "play_audio",
        json!({"query": "climate", "heard_text": "mumble something gentle"}),
        bbc_tools(),
    )
    .await;
    assert_scoped_turn_skips_aggregator(
        "weather",
        "mumble something gentle",
        "weather_query",
        json!({"horizon": "today", "heard_text": "mumble something gentle"}),
        weather_tools(),
    )
    .await;
    assert_scoped_turn_skips_aggregator(
        "timer",
        "mumble something gentle",
        "start_timer",
        json!({"duration_secs": 600, "heard_text": "mumble something gentle"}),
        timer_tools(),
    )
    .await;
    assert_scoped_turn_skips_aggregator(
        "shopping-list",
        "mumble something gentle",
        "add_to_shopping_list",
        json!({"item": "milk", "heard_text": "mumble something gentle"}),
        shopping_list_tools(),
    )
    .await;
}
