//! `/mcp/tools/add_to_shopping_list` round-trip tests. Drives the
//! WhatsApp bridge stub and asserts the orchestrator's success, retry
//! and validation behaviour (see design.md D6 / D10).

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use tower::util::ServiceExt;

#[tokio::test]
async fn add_to_shopping_list_returns_envelope_on_success() {
    let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
    let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
    let app = router(ServerState::new(cfg).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"item":"Could you Spaghetti  ","heard_text":"add spaghetti"}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let json: Value = serde_json::from_slice(&body).expect("json");

    assert_eq!(json["ok"], Value::Bool(true));
    assert_eq!(json["tool"], Value::String("add_to_shopping_list".into()));
    assert_eq!(json["error"], Value::Null);
    assert_eq!(json["result"]["item"], Value::String("spaghetti".into()));
    assert_eq!(json["result"]["group_jid"], Value::String("fam-jid@g.us".into()));
    assert_eq!(json["result"]["tier"], Value::String("wa_send".into()));
    assert_eq!(json["result"]["wa_message_id"], Value::String("ok".into()));

    let calls = calls.lock().expect("calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["recipient"], Value::String("fam-jid@g.us".into()));
    assert_eq!(calls[0]["message"], Value::String("spaghetti".into()));
}

#[tokio::test]
async fn add_to_shopping_list_validation_for_empty_item() {
    let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
    let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
    let app = router(ServerState::new(cfg).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"item":"","heard_text":"add"}"#))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["ok"], Value::Bool(false));
    assert_eq!(json["error"]["kind"], Value::String("validation".into()));

    // Bridge should NOT have been contacted.
    assert!(calls.lock().expect("calls").is_empty());
}

#[tokio::test]
async fn add_to_shopping_list_returns_send_failed_on_bridge_success_false() {
    let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::SendFailedSuccessFalse).await;
    let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
    let app = router(ServerState::new(cfg).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"item":"bread","heard_text":"add bread"}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(
        json["error"]["kind"],
        Value::String("whatsapp_send_failed".into())
    );

    // Exactly one call attempted (no retries).
    assert_eq!(calls.lock().expect("calls").len(), 1);
}

#[tokio::test]
async fn add_to_shopping_list_returns_unreachable_on_bridge_5xx_no_retry() {
    let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::Unreachable5xx).await;
    let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
    let app = router(ServerState::new(cfg).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"item":"milk","heard_text":"add milk"}"#))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(
        json["error"]["kind"],
        Value::String("whatsapp_unreachable".into())
    );

    // Exactly one call attempted (no retries — see design.md D10).
    assert_eq!(calls.lock().expect("calls").len(), 1);
}

#[tokio::test]
async fn add_to_shopping_list_validation_when_jid_unset() {
    // Default test_config has empty JID — calls should never reach the bridge.
    let app = router(ServerState::new(test_config()).expect("server state"));

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"item":"bread","heard_text":"add bread"}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["error"]["kind"], Value::String("validation".into()));
}
