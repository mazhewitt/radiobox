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
    let handled = handled_tool_names();

    // Served = the shared union filtered by the handled list, definitions
    // untouched, union order kept.
    let expected: Vec<Value> = shared
        .iter()
        .filter(|tool| handled.contains(&tool_name(tool)))
        .cloned()
        .collect();
    assert_eq!(served, expected);

    // Every handled tool comes from the shared union (no MCP-only copy).
    for name in handled {
        assert!(
            shared.iter().any(|tool| tool_name(tool) == *name),
            "handled tool `{name}` is not in the shared schema union"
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
