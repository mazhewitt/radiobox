//! shopping-list-write: what reaches the WhatsApp bridge and what is spoken
//! back, for sequential adds, verbatim conjunctions, empty items, a bridge
//! that refuses the send, and the direct (speechless) MCP path.
//!
//! Every test drives the real router against a WhatsApp bridge stub that
//! records each send and a Piper stub that records each spoken text. The
//! `/listen` tests point `OLLAMA_BASE_URL` at a stub that extracts the item,
//! so every test holds [`env_guard`].

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tower::util::ServiceExt;

/// A TTS-enabled app wired to a bridge stub in `mode` and a capturing Piper.
async fn shopping_app(
    mode: BridgeMode,
) -> (
    Router,
    Arc<Mutex<Vec<Value>>>,
    Arc<Mutex<Vec<String>>>,
    Vec<TestServer>,
) {
    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(mode).await;
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = "fam-jid@g.us".to_string();
    let app = router(ServerState::new(cfg).expect("server state"));
    (app, bridge_calls, piper_texts, vec![bridge, sat, piper])
}

/// `/listen` with a stub LLM that extracts `add_to_shopping_list { item }`.
async fn listen_with_extracted_item(
    app: Router,
    item: &str,
    heard_text: &str,
) -> (StatusCode, Value, TestServer) {
    let ollama = spawn_ollama_returning_tool(
        "add_to_shopping_list",
        json!({ "item": item, "heard_text": heard_text }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-shopping-delivery",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.expect("body");
    let parsed: Value = serde_json::from_slice(&body).expect("json body");
    (status, parsed, ollama)
}

// spec: shopping-list-write/multiple-sequential-adds-produce-multiple-messages
#[tokio::test]
async fn two_sequential_adds_send_two_ordered_single_item_messages_each_confirmed() {
    let _guard = env_guard();
    let (app, bridge_calls, piper_texts, _servers) = shopping_app(BridgeMode::Success).await;

    // WHEN the user adds spaghetti, then (a later turn) olive oil.
    let (first_status, first) = post_say_text(app.clone(), "add spaghetti to the shopping list").await;
    let (second_status, second) =
        post_say_text(app, "add olive oil to the shopping list").await;
    assert_eq!(first_status, StatusCode::OK, "{first}");
    assert_eq!(second_status, StatusCode::OK, "{second}");
    assert_eq!(first["result"]["item"], json!("spaghetti"), "{first}");
    assert_eq!(second["result"]["item"], json!("olive oil"), "{second}");

    // THEN two separate messages, in order, each with exactly one item; AND
    // nothing is combined, edited or replaced (only two plain sends happen).
    let calls = bridge_calls.lock().expect("bridge calls").clone();
    assert_eq!(calls.len(), 2, "bridge calls: {calls:?}");
    assert_eq!(calls[0]["recipient"], json!("fam-jid@g.us"));
    assert_eq!(calls[0]["message"], json!("spaghetti"));
    assert_eq!(calls[1]["recipient"], json!("fam-jid@g.us"));
    assert_eq!(calls[1]["message"], json!("olive oil"));

    // AND each add is confirmed independently.
    let spoken = piper_texts.lock().expect("piper texts").clone();
    assert_eq!(
        spoken,
        vec!["added spaghetti".to_string(), "added olive oil".to_string()]
    );
}

// spec: shopping-list-write/item-with-conjunction-is-sent-verbatim
#[tokio::test]
async fn llm_extracted_conjunction_item_is_sent_as_one_verbatim_message() {
    let _guard = env_guard();
    let (app, bridge_calls, piper_texts, _servers) = shopping_app(BridgeMode::Success).await;

    let (status, parsed, _ollama) = listen_with_extracted_item(
        app,
        "spaghetti and tomatoes",
        "add spaghetti and tomatoes to the shopping list",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {parsed}");
    assert_eq!(parsed["tool"], json!("add_to_shopping_list"), "body: {parsed}");

    // THEN exactly one message carrying the whole phrase; nothing is split.
    let calls = bridge_calls.lock().expect("bridge calls").clone();
    assert_eq!(calls.len(), 1, "bridge calls: {calls:?}");
    assert_eq!(calls[0]["message"], json!("spaghetti and tomatoes"));
    let spoken = piper_texts.lock().expect("piper texts").clone();
    assert_eq!(spoken, vec!["added spaghetti and tomatoes".to_string()]);
}

// spec: shopping-list-write/empty-or-unparseable-item-is-rejected-without-sending
#[tokio::test]
async fn llm_extracted_empty_or_blank_item_is_rejected_spoken_and_never_sent() {
    let _guard = env_guard();
    for item in ["", " "] {
        let (app, bridge_calls, piper_texts, _servers) =
            shopping_app(BridgeMode::Success).await;

        let (status, parsed, _ollama) =
            listen_with_extracted_item(app, item, "add to the shopping list").await;

        // THEN no WhatsApp message is sent.
        assert!(
            bridge_calls.lock().expect("bridge calls").is_empty(),
            "item {item:?} reached the bridge"
        );
        // AND the orchestrator speaks "I didn't catch what to add".
        let spoken = piper_texts.lock().expect("piper texts").clone();
        assert_eq!(
            spoken,
            vec!["I didn't catch what to add.".to_string()],
            "item {item:?}"
        );
        // AND error.kind "validation" with HTTP 400.
        assert_eq!(status, StatusCode::BAD_REQUEST, "item {item:?}: {parsed}");
        assert_eq!(parsed["ok"], json!(false), "item {item:?}: {parsed}");
        assert_eq!(parsed["error"]["kind"], json!("validation"), "item {item:?}");
    }
}

// spec: shopping-list-write/bridge-accepts-request-but-whatsapp-send-fails
#[tokio::test]
async fn bridge_refused_send_speaks_try_again_with_502_send_failed() {
    let _guard = env_guard();
    let (app, bridge_calls, piper_texts, _servers) =
        shopping_app(BridgeMode::SendFailedSuccessFalse).await;

    let (status, json) = post_say_text(app, "add spaghetti to the shopping list").await;

    assert_eq!(bridge_calls.lock().expect("bridge calls").len(), 1);
    let spoken = piper_texts.lock().expect("piper texts").clone();
    assert_eq!(
        spoken,
        vec!["WhatsApp didn't accept that, please try again.".to_string()]
    );
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{json}");
    assert_eq!(json["ok"], json!(false));
    assert_eq!(json["error"]["kind"], json!("whatsapp_send_failed"));
}

// spec: shopping-list-write/direct-mcp-call-posts-the-message-but-does-not-speak
#[tokio::test]
async fn direct_mcp_add_with_tts_enabled_sends_once_and_never_calls_piper() {
    let _guard = env_guard();
    let (app, bridge_calls, piper_texts, _servers) = shopping_app(BridgeMode::Success).await;

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"item":"spaghetti","heard_text":"add spaghetti"}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json");

    // THEN one message containing spaghetti goes to the configured group.
    let calls = bridge_calls.lock().expect("bridge calls").clone();
    assert_eq!(calls.len(), 1, "bridge calls: {calls:?}");
    assert_eq!(calls[0]["recipient"], json!("fam-jid@g.us"));
    assert_eq!(calls[0]["message"], json!("spaghetti"));
    // AND the response is the standard JSON envelope.
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["ok"], json!(true));
    assert_eq!(json["tool"], json!("add_to_shopping_list"));
    assert_eq!(json["error"], Value::Null);
    assert_eq!(json["result"]["item"], json!("spaghetti"));
    assert!(json["result"].get("tts").is_none(), "{json}");
    // AND Piper is NOT invoked.
    assert!(piper_texts.lock().expect("piper texts").is_empty());
}
