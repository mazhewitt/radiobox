//! shopping-list-write: a group JID that does not resolve to a group is not
//! checked at startup. Startup logs the configured value, `/health` stays
//! green with no `group_resolved` field, and the problem only shows when the
//! first send is refused by the bridge.
//!
//! Own binary on purpose: it installs a process-wide tracing subscriber to
//! capture the startup log and sets process env for `Config::from_env`.

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::{Arc, Mutex};
use tower::util::ServiceExt;

/// A typo'd group JID: well-formed, but no such group exists.
const TYPO_JID: &str = "120363999999999999@g.us";

#[derive(Clone)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl Write for LogBuf {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn install_log_capture() -> Arc<Mutex<Vec<u8>>> {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = LogBuf(buf.clone());
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    buf
}

fn load_config_with_jid(jid: &str) -> Config {
    let _guard = env_guard();
    std::env::set_var("RADIOBOX_SHOPPING_LIST_GROUP_JID", jid);
    // from_env refuses to load without an ASR endpoint.
    std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:1");
    Config::from_env().expect("config from env")
}

async fn send(app: axum::Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.oneshot(request).await.expect("response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.expect("body");
    (status, serde_json::from_slice(&body).expect("json body"))
}

// spec: shopping-list-write/misconfigured-jid-surfaces-on-first-send-not-at-startup
#[tokio::test]
async fn typo_jid_is_logged_at_startup_health_green_and_first_send_fails_spoken() {
    let logs = install_log_capture();

    // WHEN the JID does not resolve to a group AND the orchestrator starts.
    let loaded = load_config_with_jid(TYPO_JID);

    // THEN the startup log records the configured JID value.
    let log_text = String::from_utf8_lossy(&logs.lock().unwrap()).to_string();
    assert!(
        log_text
            .lines()
            .any(|l| l.contains("shopping-list group JID configured") && l.contains(TYPO_JID)),
        "startup log: {log_text}"
    );

    // The bridge is healthy but refuses sends to the unknown group.
    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(BridgeMode::SendFailedSuccessFalse).await;
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = loaded.shopping_list_group_jid.clone();
    let app = router(ServerState::new(cfg).expect("server state"));

    // AND /health reports whatsapp.reachable true with no group_resolved.
    let (status, health) = send(
        app.clone(),
        Request::builder().uri("/health").body(Body::empty()).expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{health}");
    assert_eq!(health["whatsapp"]["reachable"], json!(true), "{health}");
    assert!(
        health["whatsapp"].get("group_resolved").is_none(),
        "{health}"
    );
    assert!(bridge_calls.lock().unwrap().is_empty(), "no send before the first call");

    // AND the next add_to_shopping_list call attempts the send and returns
    // whatsapp_send_failed carrying the bridge's error text.
    let (status, mcp) = send(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/mcp/tools/add_to_shopping_list")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"item":"spaghetti","heard_text":"add spaghetti"}"#))
            .expect("request"),
    )
    .await;
    {
        let calls = bridge_calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "bridge calls: {calls:?}");
        assert_eq!(calls[0]["recipient"], json!(TYPO_JID));
    }
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{mcp}");
    assert_eq!(mcp["ok"], json!(false), "{mcp}");
    assert_eq!(mcp["error"]["kind"], json!("whatsapp_send_failed"), "{mcp}");
    assert!(
        mcp["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("group not found")),
        "{mcp}"
    );

    // AND on the voice path the fixed user-safe sentence is spoken.
    let (status, voice) = post_say_text(app, "add spaghetti to the shopping list").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{voice}");
    assert_eq!(voice["error"]["kind"], json!("whatsapp_send_failed"), "{voice}");
    assert_eq!(bridge_calls.lock().unwrap().len(), 2);
    assert_eq!(
        piper_texts.lock().unwrap().clone(),
        vec!["WhatsApp didn't accept that, please try again.".to_string()]
    );
}
