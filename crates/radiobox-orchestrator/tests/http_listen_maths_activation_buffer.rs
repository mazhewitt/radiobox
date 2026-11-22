//! Activations-buffer coverage for the maths skill.
//!
//! ASR is disabled in tests (placeholder transcript), so the parser-hit
//! path can't be exercised through `/listen`; those scenarios are covered
//! by unit tests in `skills::maths::skill::tests` and `skills::maths::parser::tests`.
//!
//! These tests cover the Gemma-fallback path end-to-end: the stub Ollama
//! returns a `calculate` or `convert` tool call, and the maths skill
//! dispatches via the deterministic backend. Asserts the
//! `radiobox.activation/v1` schema gets the right per-skill `intent`
//! fields per the activations-buffer spec scenarios.
//!
//! Covers:
//! - "Maths Gemma-fallback record carries intent.via=llm" (calculate)
//! - "Maths convert record carries from/to units" (convert with ingredient)

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

async fn await_activation_stem(dir: &std::path::Path) -> String {
    for _ in 0..100 {
        let mut stems = std::collections::BTreeSet::new();
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".tmp") {
                continue;
            }
            if let Some((stem, _)) = name.rsplit_once('.') {
                stems.insert(stem.to_string());
            }
        }
        if let Some(s) = stems.into_iter().next() {
            return s;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("activation stem never written");
}

// spec: activations-buffer/maths-gemma-fallback-record-carries-intent-via-llm
#[tokio::test]
async fn maths_calculate_listen_writes_activation_record() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "calculate",
        json!({
            "expression": "(20/100)*80",
            "heard_text": "twenty percent of eighty"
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
            "radiobox-maths-calculate-act",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let stem = await_activation_stem(tmp.path()).await;
    let json_bytes = tokio::fs::read(tmp.path().join(format!("{stem}.json")))
        .await
        .expect("read json");
    let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");

    assert_eq!(parsed["schema"], json!("radiobox.activation/v1"));
    assert_eq!(parsed["intent"]["skill"], json!("maths"));
    assert_eq!(parsed["intent"]["via"], json!("llm"));
    assert_eq!(parsed["intent"]["command"], json!("calculate"));
    assert_eq!(parsed["intent"]["args"]["expression"], json!("(20/100)*80"));
    assert_eq!(parsed["outcome"], json!("success"));
}

#[tokio::test]
async fn maths_convert_with_ingredient_listen_writes_activation_record() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "convert",
        json!({
            "value": 1,
            "from_unit": "cup",
            "to_unit": "g",
            "ingredient": "flour",
            "heard_text": "how many grams in a cup of flour"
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
            "radiobox-maths-convert-act",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let stem = await_activation_stem(tmp.path()).await;
    let json_bytes = tokio::fs::read(tmp.path().join(format!("{stem}.json")))
        .await
        .expect("read json");
    let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");

    assert_eq!(parsed["schema"], json!("radiobox.activation/v1"));
    assert_eq!(parsed["intent"]["skill"], json!("maths"));
    assert_eq!(parsed["intent"]["via"], json!("llm"));
    assert_eq!(parsed["intent"]["command"], json!("convert"));
    assert_eq!(parsed["intent"]["args"]["value"], json!(1.0));
    assert_eq!(parsed["intent"]["args"]["from_unit"], json!("cup"));
    assert_eq!(parsed["intent"]["args"]["to_unit"], json!("g"));
    assert_eq!(parsed["intent"]["args"]["ingredient"], json!("flour"));
    assert_eq!(parsed["outcome"], json!("success"));
}

#[tokio::test]
async fn maths_unsupported_unit_listen_writes_outcome_refused() {
    // Spec scenario: "Maths fallback-template record carries outcome=refused".
    // The skill returns Ok(SkillOutcome) with result.state="unsupported_unit"
    // (or "fallback_template", "evaluation_failed", "unsupported_ingredient");
    // the activation writer must surface this as Outcome::Refused, not
    // Success — refusal is not an error, but it is not success either.
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "convert",
        json!({
            "value": 100,
            "from_unit": "celsius",
            "to_unit": "g",
            "heard_text": "how many grams in 100 celsius"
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
            "radiobox-maths-refused-act",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let stem = await_activation_stem(tmp.path()).await;
    let json_bytes = tokio::fs::read(tmp.path().join(format!("{stem}.json")))
        .await
        .expect("read json");
    let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");

    assert_eq!(parsed["intent"]["skill"], json!("maths"));
    assert_eq!(parsed["intent"]["via"], json!("llm"));
    assert_eq!(parsed["intent"]["command"], json!("convert"));
    assert_eq!(parsed["outcome"], json!("refused"));
    assert!(
        parsed.get("error").is_none() || parsed["error"].is_null(),
        "refused turns must not carry an error string: {parsed}"
    );
}
