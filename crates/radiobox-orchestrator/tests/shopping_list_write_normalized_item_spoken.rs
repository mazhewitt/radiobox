//! shopping-list-write: "Item is normalized before sending".
//!
//! Drives the LLM path of `/listen` with a stub Ollama that extracts
//! `add_to_shopping_list { item: "Could you Spaghetti  " }`, a WhatsApp
//! bridge stub that records what it is sent, and a Piper stub that records
//! what it is asked to speak.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

// spec: shopping-list-write/item-is-normalized-before-sending
#[tokio::test]
async fn llm_extracted_item_is_normalized_before_bridge_send_and_spoken_confirmation() {
    let _guard = env_guard();
    // WHEN the LLM extracts a mixed-case, courtesy-prefixed, padded item.
    let ollama = spawn_ollama_returning_tool(
        "add_to_shopping_list",
        json!({
            "item": "Could you Spaghetti  ",
            "heard_text": "could you add spaghetti to the shopping list"
        }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = "fam-jid@g.us".to_string();

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-shopping-normalized-item",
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
    assert_eq!(status, StatusCode::OK, "body: {parsed}");
    assert_eq!(parsed["tool"], json!("add_to_shopping_list"), "body: {parsed}");

    // THEN the WhatsApp message body is `spaghetti`.
    let calls = bridge_calls.lock().expect("bridge calls").clone();
    assert_eq!(calls.len(), 1, "bridge calls: {calls:?}");
    assert_eq!(calls[0]["message"], json!("spaghetti"));

    // AND the spoken confirmation is "added spaghetti".
    let spoken = piper_texts.lock().expect("piper texts").clone();
    assert_eq!(spoken, vec!["added spaghetti".to_string()]);
}
