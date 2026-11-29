//! /mcp/tools + /health snapshot tests. Lives at the integration-test
//! level so http.rs doesn't need to re-export private surfaces.

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use tower::util::ServiceExt;

#[tokio::test]
async fn get_tool_schemas_returns_contract_names() {
    let app = router(ServerState::new(test_config()).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/mcp/tools")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);

    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let tools: Vec<Value> = serde_json::from_slice(&body).expect("tool schema JSON");
    let names: Vec<_> = tools
        .into_iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap().to_string())
        .collect();

    // The MCP surface advertises only what it can RUN: the aggregator's tool
    // union filtered to the tools with an MCP handler (option 2 of
    // `.scratch/archive/mcp-tool-handler-parity/01-non-bbc-tools-have-no-post-handler.md`,
    // decided 2026-09-21). The timer, weather, maths, waste-collection, lights
    // and help tools stay in the union for the voice bridge but are no longer
    // advertised here — they answered "unknown MCP tool" on POST. Order is the
    // union's order, filtered.
    assert_eq!(
        names,
        vec![
            "play_live_radio",
            "play_audio",
            // list_episodes is the spoken-list tool added by
            // `bbc-episode-topic-and-list`.
            "list_episodes",
            "playback_control",
            // GET /mcp/tools/now_playing — a handled tool, GET-only.
            "now_playing",
            "add_to_shopping_list",
            // play_spotify is in the aggregator union (ASR-degraded safety
            // net) AND has a POST handler — see
            // `feedback_add_play_spotify_to_aggregator`.
            "play_spotify",
            // MCP-only replay diagnostic (`mcp_only_tools`), served after
            // the union and never shipped to the voice model.
            "search_spotify",
        ]
    );
}

#[tokio::test]
async fn weather_query_schema_carries_optional_location_with_omit_rule() {
    // weather_query has no MCP handler, so it is no longer advertised on
    // `GET /mcp/tools` (see `get_tool_schemas_returns_contract_names`). This
    // test is about the SCHEMA, not the endpoint, so it reads the shared
    // source of truth the voice bridge ships.
    let tools = radiobox_common::skill_prompts::default_intent_tools();
    let weather = tools
        .iter()
        .find(|t| t["function"]["name"] == "weather_query")
        .expect("weather_query tool is present");

    let props = &weather["function"]["parameters"]["properties"];
    let location = props
        .get("location")
        .expect("weather_query schema must carry a `location` property");
    assert_eq!(
        location["type"], "string",
        "location must be a string property"
    );
    let description = location["description"]
        .as_str()
        .expect("location property must carry a description");
    assert!(
        description.contains("Omit when the user does not name a place"),
        "location description must teach the omit rule; got: {description}"
    );

    // `location` is NOT in the `required` list — the field is optional.
    let required = weather["function"]["parameters"]["required"]
        .as_array()
        .expect("weather_query parameters.required is an array");
    assert!(
        !required.iter().any(|v| v == "location"),
        "location must NOT be required; got required: {required:?}"
    );
}

#[tokio::test]
async fn health_includes_whatsapp_block() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (bridge, _calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
    let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
    let app = router(ServerState::new(cfg).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");

    assert_eq!(json["whatsapp"]["reachable"], Value::Bool(true));
    assert_eq!(
        json["whatsapp"]["group_jid"],
        Value::String("fam-jid@g.us".into())
    );
    assert!(json["whatsapp"]["base_url"].is_string());
    assert!(json["whatsapp"]["last_check"].is_string());
    // No `group_resolved` field — bridge has no list_chats over HTTP, see design.md D6.
    assert!(json["whatsapp"].get("group_resolved").is_none());

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

// whatsapp-bridge-stability/06 unit 2: a 503 bridge health carrying `reason`
// surfaces that reason instead of the generic "not authenticated" text.
#[tokio::test]
async fn health_whatsapp_block_reports_bridge_reason() {
    let _guard = env_guard();
    let (bridge, _calls) = spawn_whatsapp_bridge_stub_with_health(
        BridgeMode::NotConnected500,
        Some("client_outdated"),
    )
    .await;
    let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["whatsapp"]["reachable"], Value::Bool(true));
    assert_eq!(
        json["whatsapp"]["reason"],
        Value::String("client_outdated".into())
    );
}

#[tokio::test]
async fn health_includes_spotify_block_and_degraded_does_not_flip_status() {
    // A revoked/missing Spotify token must be *visible* on /health (the
    // 2026-06-27 revocation went undetected for 11 days) but must NOT flip
    // the overall response — /health drives Quadlet HealthOnFailure=kill,
    // and a dead token is not a liveness failure.
    let mut cfg = test_config();
    cfg.spotify_token_path = std::env::temp_dir().join("radiobox-test-no-such-spotify-token.json");
    let app = router(ServerState::new(cfg).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    // Degraded Spotify stays HTTP 200 — informational only.
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");

    assert_eq!(json["spotify"]["configured"], Value::Bool(false));
    assert_eq!(json["spotify"]["degraded"], Value::Bool(true));
    assert!(
        json["spotify"]["reason"]
            .as_str()
            .expect("degraded spotify must carry a reason")
            .contains("no-such-spotify-token"),
        "reason should name the unreadable token file, got: {}",
        json["spotify"]["reason"]
    );
}

/// The `tool_call` block is a SIBLING of `ranker`, not a replacement for it:
/// `deploy/ansible/roles/verification/tasks/main.yml`, the provisioned
/// Grafana rule and the `content-resolution` spec all key off `ranker`, so
/// this test pins both blocks at once. A never-run probe reads `"unknown"` —
/// never `"ok"` — and neither block may flip the overall response.
// spec: content-resolution/a-probe-that-has-never-run-reads-unknown-not-ok
#[tokio::test]
async fn health_includes_tool_call_block_alongside_an_unchanged_ranker_block() {
    let app = router(ServerState::new(test_config()).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");

    // The pre-existing block, untouched.
    assert_eq!(json["ranker"]["status"], Value::String("unknown".into()));
    assert_eq!(json["ranker"]["last_probe_at"], Value::Null);
    assert!(json["ranker"].get("reason").is_none());

    // The new sibling, same shape.
    let tool_call = json
        .get("tool_call")
        .expect("/health must carry a top-level `tool_call` block");
    assert_eq!(tool_call["status"], Value::String("unknown".into()));
    assert!(
        tool_call.get("last_probe_at").is_some(),
        "last_probe_at must be serialised (null), not omitted: {tool_call}"
    );
    assert_eq!(tool_call["last_probe_at"], Value::Null);
    assert!(
        tool_call.get("reason").is_none(),
        "a never-run probe carries no reason: {tool_call}"
    );
}

/// Spec `mcp-tool-surface/play_audio schema declares name, heard_text and
/// an optional episode` — the wire surface must carry the optional
/// `episode` property with the verbatim-token rule in its description.
#[tokio::test]
async fn play_audio_schema_carries_optional_episode_with_verbatim_rule() {
    let app = router(ServerState::new(test_config()).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/mcp/tools")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);

    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let tools: Vec<Value> = serde_json::from_slice(&body).expect("tool schema JSON");
    let play_audio = tools
        .iter()
        .find(|t| t["function"]["name"] == "play_audio")
        .expect("play_audio tool is present");

    let props = &play_audio["function"]["parameters"]["properties"];
    assert_eq!(props["name"]["type"], "string");
    assert_eq!(props["heard_text"]["type"], "string");
    let episode = props
        .get("episode")
        .expect("play_audio schema must carry an `episode` property");
    assert_eq!(episode["type"], "string", "episode must be a string");
    let description = episode["description"]
        .as_str()
        .expect("episode property must carry a description");
    for anchor in ["VERBATIM", "'the'", "'episode'", "'one'", "UNSET"] {
        assert!(
            description.contains(anchor),
            "episode description must teach the verbatim-token rule ({anchor}); got: {description}"
        );
    }

    let required = play_audio["function"]["parameters"]["required"]
        .as_array()
        .expect("play_audio parameters.required is an array");
    assert!(
        required.iter().any(|v| v == "name") && required.iter().any(|v| v == "heard_text"),
        "name and heard_text stay required; got: {required:?}"
    );
    assert!(
        !required.iter().any(|v| v == "episode"),
        "episode must NOT be required; got required: {required:?}"
    );
}

/// Spec `speech-understanding` / "Adding a tool surfaces in both places
/// automatically" and `mcp-tool-surface` / "Tool schemas are discoverable":
/// the advertised set and the handled set are the same set.
///
/// Forward direction: every tool `GET /mcp/tools` advertises answers its
/// `POST /mcp/tools/<name>` handler. Posting an empty body may be rejected as
/// a VALIDATION error (missing arguments), but never as "unknown MCP tool".
/// `now_playing` is a GET-only tool, so it is checked on its GET route.
///
/// Inverse direction: every name `post_tool` routes is advertised, so wiring a
/// handler without adding it to the advertised list fails here.
// spec: speech-understanding/adding-a-tool-surfaces-in-both-places-automatically
// spec: mcp-tool-surface/get-mcp-tools-returns-exactly-the-handled-schemas
// spec: speech-understanding/a-test-asserts-schema-parity-between-voice-bridge-and-mcp-surface
#[tokio::test]
async fn every_advertised_tool_has_a_handler() {
    let app = router(ServerState::new(test_config()).expect("server state"));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/mcp/tools")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let tools: Vec<Value> = serde_json::from_slice(&body).expect("tool schema JSON");
    let advertised: Vec<String> = tools
        .iter()
        .map(|tool| {
            tool["function"]["name"]
                .as_str()
                .expect("tool name")
                .to_string()
        })
        .collect();
    assert!(!advertised.is_empty(), "GET /mcp/tools advertised nothing");

    for name in &advertised {
        // `now_playing` is served as GET /mcp/tools/now_playing; the POST
        // route would (correctly) not know it.
        let request = if name == "now_playing" {
            Request::builder()
                .uri("/mcp/tools/now_playing")
                .body(Body::empty())
                .expect("request")
        } else {
            Request::builder()
                .method("POST")
                .uri(format!("/mcp/tools/{name}"))
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .expect("request")
        };
        let response = app.clone().oneshot(request).await.expect("response");
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body bytes");
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("unknown MCP tool"),
            "tool `{name}` is advertised by GET /mcp/tools but has no handler: {text}"
        );
    }

    // Inverse: nothing the orchestrator can run is left unadvertised.
    let mut handled: Vec<&str> = radiobox_orchestrator::http::handled_tool_names().to_vec();
    handled.sort_unstable();
    let mut advertised_sorted: Vec<&str> = advertised.iter().map(String::as_str).collect();
    advertised_sorted.sort_unstable();
    assert_eq!(
        advertised_sorted, handled,
        "GET /mcp/tools must advertise exactly the tools post_tool (plus the \
         GET-only now_playing) can run"
    );
}

async fn served_tool_schemas() -> Vec<Value> {
    let app = router(ServerState::new(test_config()).expect("server state"));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/mcp/tools")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    serde_json::from_slice(&body).expect("tool schema JSON")
}

fn served_tool<'a>(tools: &'a [Value], name: &str) -> &'a Value {
    tools
        .iter()
        .find(|t| t["function"]["name"] == name)
        .unwrap_or_else(|| panic!("{name} tool is present"))
}

// spec: mcp-tool-surface/get-mcp-tools-returns-exactly-the-handled-schemas
#[tokio::test]
async fn get_tool_schemas_returns_eight_openai_compat_definitions() {
    let tools = served_tool_schemas().await;
    assert_eq!(tools.len(), 8, "GET /mcp/tools must list eight tools: {tools:?}");

    let mut names = Vec::new();
    for tool in &tools {
        let object = tool.as_object().expect("tool definition is an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["function", "type"], "tool shape: {tool}");
        assert_eq!(tool["type"], "function");
        let function = tool["function"].as_object().expect("function object");
        names.push(function["name"].as_str().expect("name is a string"));
        assert!(
            function["description"].as_str().is_some_and(|d| !d.is_empty()),
            "description must be a non-empty string: {tool}"
        );
        assert!(
            function["parameters"].is_object(),
            "parameters must be an object: {tool}"
        );
    }

    let mut sorted = names.clone();
    sorted.sort_unstable();
    let mut expected = vec![
        "play_live_radio",
        "play_audio",
        "list_episodes",
        "playback_control",
        "now_playing",
        "add_to_shopping_list",
        "play_spotify",
        "search_spotify",
    ];
    expected.sort_unstable();
    assert_eq!(sorted, expected);

    let mut handled: Vec<&str> = radiobox_orchestrator::http::handled_tool_names().to_vec();
    handled.sort_unstable();
    assert_eq!(sorted, handled, "served set must equal the handled set");
}

// spec: mcp-tool-surface/play-audio-schema-declares-name-heard-text-and-an-optional-episode
#[tokio::test]
async fn play_audio_episode_description_passes_topic_phrase_through() {
    let tools = served_tool_schemas().await;
    let play_audio = served_tool(&tools, "play_audio");
    let params = &play_audio["function"]["parameters"];
    let props = params["properties"].as_object().expect("properties object");
    for field in ["name", "heard_text", "episode"] {
        assert_eq!(props[field]["type"], "string", "{field} must be a string");
    }
    let required = params["required"].as_array().expect("required array");
    assert!(required.iter().any(|v| v == "name"));
    assert!(required.iter().any(|v| v == "heard_text"));
    assert!(!required.iter().any(|v| v == "episode"));

    let description = props["episode"]["description"]
        .as_str()
        .expect("episode description");
    for anchor in [
        "VERBATIM",
        "'the'",
        "'episode'",
        "'one'",
        "topic phrase",
        "'about card shuffles'",
        "episode='about card shuffles'",
        "copy a topic phrase verbatim",
        "UNSET for a plain programme request",
    ] {
        assert!(
            description.contains(anchor),
            "episode description must carry `{anchor}`; got: {description}"
        );
    }
}

// spec: mcp-tool-surface/list-episodes-schema-declares-name-and-heard-text
#[tokio::test]
async fn list_episodes_schema_declares_only_name_and_heard_text() {
    let tools = served_tool_schemas().await;
    let list_episodes = served_tool(&tools, "list_episodes");
    let params = &list_episodes["function"]["parameters"];
    let props = params["properties"].as_object().expect("properties object");
    let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["heard_text", "name"], "nothing else is declared");
    assert_eq!(props["name"]["type"], "string");
    assert_eq!(props["heard_text"]["type"], "string");
    let mut required: Vec<&str> = params["required"]
        .as_array()
        .expect("required array")
        .iter()
        .map(|v| v.as_str().expect("required name"))
        .collect();
    required.sort_unstable();
    assert_eq!(required, vec!["heard_text", "name"]);

    let description = list_episodes["function"]["description"]
        .as_str()
        .expect("list_episodes description");
    for anchor in [
        "BBC programme",
        "what other X episodes are there",
        "haven't I heard",
        "Never plays anything",
    ] {
        assert!(
            description.contains(anchor),
            "list_episodes description must carry `{anchor}`; got: {description}"
        );
    }
}
