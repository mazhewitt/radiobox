//! shopping-list-write: the utterance "Hey Jarvis, add spaghetti to the
//! shopping list" through `/listen` posts exactly one WhatsApp message to
//! the configured group, speaks "added spaghetti", and returns the full
//! voice-path envelope (including the `tts` diagnostic).
//!
//! The utterance reaches the orchestrator as a transcript from a scripted
//! ASR stub. Ollama points at a closed port, so the item can only come
//! from the transcript through the skill's own routing, never from a
//! canned tool call.

mod http_common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::transport::Server;
use tonic::{Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

const GROUP_JID: &str = "120363000000000077@g.us";
const UTTERANCE: &str = "Hey Jarvis, add spaghetti to the shopping list.";

/// ASR stub that answers successive transcribe calls from a script and
/// counts how many it served.
struct ScriptedAsr {
    script: Mutex<VecDeque<&'static str>>,
    served: Arc<Mutex<usize>>,
}

#[tonic::async_trait]
impl Asr for ScriptedAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        let transcript = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .expect("ASR stub called more often than scripted");
        *self.served.lock().unwrap() += 1;
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(script: &[&'static str]) -> (String, Arc<Mutex<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let served = Arc::new(Mutex::new(0));
    let asr = ScriptedAsr {
        script: Mutex::new(script.iter().copied().collect()),
        served: served.clone(),
    };
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(asr))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    (format!("http://{addr}"), served)
}

// spec: shopping-list-write/successful-single-item-add-posts-one-whatsapp-message
#[tokio::test]
async fn listen_add_spaghetti_sends_one_message_speaks_and_returns_full_envelope() {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let (asr_url, asr_served) = spawn_asr_stub(&[UTTERANCE]).await;
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.asr_url = asr_url;
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = GROUP_JID.to_string();
    let app = router(ServerState::new(cfg).expect("server state"));

    let started = Instant::now();
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-shopping-single-add",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let elapsed = started.elapsed();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.expect("body");
    let json: Value = serde_json::from_slice(&body).expect("json body");

    match prev_ollama {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }

    // WHEN: the utterance was transcribed by ASR (not placeholder text).
    assert_eq!(*asr_served.lock().unwrap(), 1, "ASR must transcribe the utterance: {json}");

    // THEN exactly one message containing spaghetti goes to the configured
    // group, within 5 s of the utterance ending.
    let calls = bridge_calls.lock().expect("bridge calls").clone();
    assert_eq!(calls.len(), 1, "bridge calls: {calls:?} envelope: {json}");
    assert_eq!(calls[0]["recipient"], json!(GROUP_JID));
    assert!(
        calls[0]["message"].as_str().is_some_and(|m| m.contains("spaghetti")),
        "{calls:?}"
    );
    assert!(elapsed < Duration::from_secs(5), "took {elapsed:?}");

    // AND "added spaghetti" is spoken through Piper.
    assert_eq!(
        piper_texts.lock().expect("piper texts").clone(),
        vec!["added spaghetti".to_string()]
    );

    // AND the /listen envelope carries the full result with a tts diagnostic.
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["ok"], json!(true), "{json}");
    assert_eq!(json["tool"], json!("add_to_shopping_list"), "{json}");
    assert_eq!(json["error"], Value::Null, "{json}");
    let result = &json["result"];
    assert_eq!(result["item"], json!("spaghetti"), "{json}");
    assert_eq!(result["group_jid"], json!(GROUP_JID), "{json}");
    assert_eq!(result["wa_message_id"], json!("ok"), "{json}");
    assert_eq!(result["tier"], json!("wa_send"), "{json}");
    assert!(result["tts"].is_object(), "tts diagnostic missing: {json}");
}
