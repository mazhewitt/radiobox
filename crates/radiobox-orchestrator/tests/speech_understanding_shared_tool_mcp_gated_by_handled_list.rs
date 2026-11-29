//! A tool added to the shared schema union reaches `GET /mcp/tools` only once
//! it is in the orchestrator's handled-tool list: the endpoint serves the
//! union filtered by `handled_tool_names`, byte-identical and in union order,
//! and every union tool outside that list stays unadvertised.

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::http::{handled_tool_names, router};
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use tower::util::ServiceExt;

fn tool_name(tool: &Value) -> &str {
    tool["function"]["name"].as_str().expect("tool name")
}

// spec: speech-understanding/adding-a-tool-surfaces-in-both-places-automatically
#[tokio::test]
async fn mcp_tools_advertises_a_shared_tool_only_when_it_is_handled() {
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
    let served: Vec<Value> = serde_json::from_slice(&body).expect("tool schema JSON");

    let shared = radiobox_common::skill_prompts::default_intent_tools();
    let mcp_only = radiobox_common::skill_prompts::mcp_only_tools();
    let handled = handled_tool_names();

    // Served = the shared union, then the MCP-only diagnostics, filtered by
    // the handled list, definitions untouched, order kept.
    let expected: Vec<Value> = shared
        .iter()
        .chain(mcp_only.iter())
        .filter(|tool| handled.contains(&tool_name(tool)))
        .cloned()
        .collect();
    assert_eq!(served, expected);

    // Every handled tool comes from the shared module: the voice union or
    // its MCP-only list, never a copy restated in the orchestrator. An
    // MCP-only tool is never shipped to the voice model.
    for name in handled {
        let in_union = shared.iter().any(|tool| tool_name(tool) == *name);
        let in_mcp_only = mcp_only.iter().any(|tool| tool_name(tool) == *name);
        assert!(
            in_union != in_mcp_only,
            "handled tool `{name}` must be in exactly one of the shared union and mcp_only_tools"
        );
    }

    // A shared tool with no handler-list entry is not advertised.
    let unhandled: Vec<&str> = shared
        .iter()
        .map(tool_name)
        .filter(|name| !handled.contains(name))
        .collect();
    assert!(
        unhandled.contains(&"weather_query"),
        "fixture: the union carries tools the MCP surface does not handle: {unhandled:?}"
    );
    for name in &unhandled {
        assert!(
            !served.iter().any(|tool| tool_name(tool) == *name),
            "unhandled shared tool `{name}` must not be advertised"
        );
    }
}
