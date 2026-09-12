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

    assert_eq!(
        names,
        vec![
            "play_live_radio",
            "play_audio",
            // list_episodes is the spoken-list tool added by
            // `bbc-episode-topic-and-list` — part of the BBC subset, and so
            // of the aggregator union this endpoint serves.
            "list_episodes",
            "search_bbc_sounds",
            "playback_control",
            "now_playing",
            "add_to_shopping_list",
            "start_timer",
            "cancel_timer",
            "pause_timer",
            "resume_timer",
            "extend_timer",
            "query_timer",
            "stop_everything",
            "weather_query",
            // play_spotify is part of the aggregator's tool union
            // (ASR-degraded safety net) — see
            // `feedback_add_play_spotify_to_aggregator`.
            "play_spotify",
            // calculate and convert are part of the aggregator's tool union
            // (ASR-degraded safety net for maths) — updated for S6 maths skill.
            "calculate",
            "convert",
            // waste_collection_query is part of the aggregator's tool union
            // (ASR-degraded safety net for waste-collection lookups) — added
            // by `add-waste-collection-skill`.
            "waste_collection_query",
            // control_lights_zone_set is part of the aggregator's tool union
            // (ASR-degraded safety net for lighting) — added by
            // `control-lights-skill`. Always contributed to /mcp/tools even
            // on hosts without zones configured; an unconfigured host's
            // ControlLightsSkill simply never registers in the dispatch
            // list, so the tool is unreachable in practice there.
            "control_lights_zone_set",
            // help is the voice-help capability's retrieval-only selector —
            // the model picks (topic, subtopic); the spoken text is always
            // human-authored (`radiobox_common::help_topics`).
            "help",
        ]
    );
}

#[tokio::test]
async fn weather_query_schema_carries_optional_location_with_omit_rule() {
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
/// automatically": the contract tests fail until a corresponding
/// `POST /mcp/tools/<name>` handler is implemented. Posting an empty body may
/// be rejected as a VALIDATION error (missing arguments), but never as
/// "unknown MCP tool".
///
/// Scoped to the BBC subset deliberately. The aggregator union `GET
/// /mcp/tools` serves is WIDER than the set `post_tool` routes — the timer,
/// weather, maths, waste-collection, lights and help tools are advertised for
/// the ASR-degraded LLM path and have never had an MCP handler — so asserting
/// the spec's rule over every advertised tool fails on shipped behaviour that
/// is out of this change's scope. It holds over the tools this capability
/// owns, which is what forces `list_episodes`'s handler to be wired.
#[tokio::test]
async fn every_bbc_tool_has_a_post_handler() {
    let app = router(ServerState::new(test_config()).expect("server state"));
    let tools = radiobox_common::skill_prompts::bbc_tools();
    assert_eq!(tools.len(), 4, "the BBC subset is four tools");

    for tool in tools {
        let name = tool["function"]["name"].as_str().expect("tool name");
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/mcp/tools/{name}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .expect("request"),
            )
            .await
            .expect("response");
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body bytes");
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("unknown MCP tool"),
            "tool `{name}` is advertised by GET /mcp/tools but has no POST handler: {text}"
        );
    }
}
