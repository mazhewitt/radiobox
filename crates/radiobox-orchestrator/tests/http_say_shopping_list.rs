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
    assert_eq!(
        json["result"]["group_jid"],
        Value::String("fam-jid@g.us".into())
    );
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
                .body(Body::from(r#"{"item":"bread","heard_text":"add bread"}"#))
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

// spec: shopping-list-write/bridge-unreachable-produces-a-spoken-failure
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
                .body(Body::from(r#"{"item":"bread","heard_text":"add bread"}"#))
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

// whatsapp-bridge-stability/03: on a bridge-Unreachable failure, the spoken
// reply depends on the host `unpaired` sentinel written by the paired-check.
// Driven end-to-end through `/say` so a missing sentinel check at the
// shopping.rs construction site, or the flag dropped across the
// AppError -> SkillFailure -> AppError round-trip, both show up in the
// exact text Piper is asked to speak.
async fn say_add_milk_with_unreachable_bridge(
    sentinel_present: bool,
) -> (StatusCode, Value, Vec<String>) {
    let (bridge, _calls) = spawn_whatsapp_bridge_stub(BridgeMode::Unreachable5xx).await;
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let sentinel = dir.path().join("unpaired");
    if sentinel_present {
        std::fs::write(&sentinel, "").expect("write sentinel");
    }
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = "fam-jid@g.us".to_string();
    cfg.whatsapp_unpaired_sentinel = sentinel;
    let app = router(ServerState::new(cfg).expect("server state"));
    let (status, json) = post_say_text(app, "add milk to the shopping list").await;
    let spoken = piper_texts.lock().expect("piper texts").clone();
    (status, json, spoken)
}

#[tokio::test]
async fn say_shopping_list_unreachable_while_unpaired_speaks_repair_notice() {
    let (status, json, spoken) = say_add_milk_with_unreachable_bridge(true).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{json}");
    assert_eq!(
        json["error"]["kind"],
        Value::String("whatsapp_unreachable".into())
    );
    assert_eq!(
        spoken,
        vec!["WhatsApp is logged out and needs re-pairing.".to_string()]
    );
}

// spec: shopping-list-write/bridge-unreachable-produces-a-spoken-failure
#[tokio::test]
async fn say_shopping_list_unreachable_without_sentinel_keeps_generic_reply() {
    let (status, json, spoken) = say_add_milk_with_unreachable_bridge(false).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{json}");
    assert_eq!(
        json["error"]["kind"],
        Value::String("whatsapp_unreachable".into())
    );
    assert_eq!(
        spoken,
        vec!["I couldn't reach WhatsApp, please try again.".to_string()]
    );
}

// whatsapp-bridge-stability/06 unit 2: the bridge's /api/health `reason`
// drives the spoken reply. Real bodies: send 500 "Not connected to WhatsApp",
// health 503 with `reason`.
async fn say_add_milk_with_bridge_reason(
    reason: &'static str,
    sentinel_present: bool,
) -> (StatusCode, Value, Vec<String>) {
    let (bridge, _calls) =
        spawn_whatsapp_bridge_stub_with_health(BridgeMode::NotConnected500, Some(reason)).await;
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let sentinel = dir.path().join("unpaired");
    if sentinel_present {
        std::fs::write(&sentinel, "").expect("write sentinel");
    }
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = "fam-jid@g.us".to_string();
    cfg.whatsapp_unpaired_sentinel = sentinel;
    let app = router(ServerState::new(cfg).expect("server state"));
    let (status, json) = post_say_text(app, "add milk to the shopping list").await;
    let spoken = piper_texts.lock().expect("piper texts").clone();
    (status, json, spoken)
}

#[tokio::test]
async fn say_shopping_list_client_outdated_speaks_software_update_notice() {
    let (status, json, spoken) = say_add_milk_with_bridge_reason("client_outdated", false).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{json}");
    assert_eq!(
        json["error"]["kind"],
        Value::String("whatsapp_unreachable".into())
    );
    assert_eq!(
        spoken,
        vec!["WhatsApp needs a software update before I can send messages.".to_string()]
    );
}

#[tokio::test]
async fn say_shopping_list_unpaired_sentinel_wins_over_client_outdated() {
    let (_status, _json, spoken) = say_add_milk_with_bridge_reason("client_outdated", true).await;
    assert_eq!(
        spoken,
        vec!["WhatsApp is logged out and needs re-pairing.".to_string()]
    );
}

#[tokio::test]
async fn say_shopping_list_plain_disconnected_reason_keeps_generic_reply() {
    let (_status, _json, spoken) = say_add_milk_with_bridge_reason("disconnected", false).await;
    assert_eq!(
        spoken,
        vec!["I couldn't reach WhatsApp, please try again.".to_string()]
    );
}
