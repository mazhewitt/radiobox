//! whatsapp-control: `/health` reports the control-group JID configured via
//! `RADIOBOX_CONTROL_GROUP_JID`, and advertises the inbound listener.
//!
//! This binary holds a single test, so setting process env here cannot race
//! another test reading it.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use tower::util::ServiceExt;

// spec: whatsapp-control/health-reports-the-configured-control-jid
#[tokio::test]
async fn health_reports_configured_control_group_jid_and_inbound_listener() {
    let jid = "120363000000000042@g.us";
    std::env::set_var("RADIOBOX_CONTROL_GROUP_JID", jid);
    std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:8645");
    // Point the bridge at a closed port so the probe fails fast offline.
    std::env::set_var("RADIOBOX_WHATSAPP_BRIDGE_URL", "http://127.0.0.1:1");

    let cfg = Config::from_env().expect("config from env");
    let state = ServerState::new(cfg).expect("server state");

    let response = router(state)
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

    assert_eq!(
        json["whatsapp"]["control_group_jid"],
        Value::String(jid.to_string()),
        "body: {json}"
    );
    assert_eq!(json["whatsapp"]["inbound_listener"], Value::Bool(true), "body: {json}");
}
