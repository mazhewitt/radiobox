//! shopping-list-write: "Bridge unreachable while unpaired speaks a re-pair
//! notice", every clause in one test: spoken text, 503 + kind, a single
//! bridge attempt (no retry) and the `whatsapp.failure=unpaired` log marker.
//!
//! Own binary on purpose: it installs a process-wide tracing subscriber to
//! capture the warning. The fmt layer renders the `&str` field quoted:
//! `whatsapp.failure="unpaired"`.

mod http_common;

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::json;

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

fn captured_logs() -> &'static Arc<Mutex<Vec<u8>>> {
    static LOGS: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();
    LOGS.get_or_init(|| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let writer = LogBuf(buf.clone());
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .init();
        buf
    })
}

// spec: shopping-list-write/bridge-unreachable-while-unpaired-speaks-a-re-pair-notice
#[tokio::test]
async fn unreachable_bridge_with_unpaired_sentinel_speaks_repair_503_no_retry_and_logs_marker() {
    let _guard = env_guard();
    captured_logs();
    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(BridgeMode::Unreachable5xx).await;
    let (sat, _sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let sentinel = dir.path().join("unpaired");
    std::fs::write(&sentinel, "").expect("write sentinel");
    let mut cfg = config_with_tts_satellite(&piper.base_url, &sat.base_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.shopping_list_group_jid = "fam-jid@g.us".to_string();
    cfg.whatsapp_unpaired_sentinel = sentinel;
    let app = router(ServerState::new(cfg).expect("server state"));

    let (status, body) = post_say_text(app, "add spaghetti to the shopping list").await;

    let spoken = piper_texts.lock().expect("piper texts").clone();
    assert_eq!(
        spoken,
        vec!["WhatsApp is logged out and needs re-pairing.".to_string()]
    );
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"]["kind"], json!("whatsapp_unreachable"));
    assert_eq!(bridge_calls.lock().expect("bridge calls").len(), 1, "retried");
    let logs = String::from_utf8_lossy(&captured_logs().lock().unwrap()).to_string();
    assert!(
        logs.lines()
            .any(|l| l.contains("WARN") && l.contains(r#"whatsapp.failure="unpaired""#)),
        "logs: {logs}"
    );
}
