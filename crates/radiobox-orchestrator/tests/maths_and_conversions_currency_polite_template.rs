//! Maths skill: a currency-conversion request ("how many euros in 100
//! pounds") gets the polite unsupported-unit template and the activation
//! record says `refused`.
//!
//! "euros" is not a known unit, so the deterministic parser misses and the
//! turn falls to the scoped Gemma call. The stub Ollama returns the
//! `convert` call Gemma would make (pounds -> euros); the unit table has no
//! entry for it, so the skill speaks "I can't convert ...".

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::maths::{parser, units};
use serde_json::{json, Value};
use tower::util::ServiceExt;

const UTTERANCE: &str = "how many euros in 100 pounds";

async fn await_activation_json(dir: &std::path::Path) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                return serde_json::from_slice(&bytes).expect("parse json");
            }
        }
        assert!(std::time::Instant::now() < deadline, "activation record never written");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

// spec: maths-and-conversions/currency-conversion-request-polite-template
#[test]
fn currency_request_has_no_unit_table_entry_and_no_parser_match() {
    // The unit table has no GBP->EUR entry: "euros" is not a unit at all.
    assert_eq!(units::normalise_unit("euros"), None);
    assert!(units::convert(100.0, "pounds", "euros", None).is_err());
    // The parser does not match the utterance, so the turn goes to Gemma.
    assert!(parser::parse_maths(UTTERANCE).is_none());
}

// spec: maths-and-conversions/currency-conversion-request-polite-template
#[tokio::test]
async fn currency_request_speaks_unsupported_unit_template_and_records_refused() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "convert",
        json!({
            "value": 100,
            "from_unit": "pounds",
            "to_unit": "euros",
            "heard_text": UTTERANCE
        }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);

    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-maths-currency-act",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json");

    assert_eq!(body["result"]["state"], json!("unsupported_unit"), "{body}");
    assert_eq!(
        body["result"]["spoken"],
        json!("I can't convert pounds to euros."),
        "{body}"
    );

    let record = await_activation_json(tmp.path()).await;
    assert_eq!(record["intent"]["skill"], json!("maths"));
    assert_eq!(record["intent"]["command"], json!("convert"));
    assert_eq!(record["outcome"], json!("refused"), "{record}");
}
