//! maths-and-conversions: "Convert 200 grams to ounces".
//!
//! Drives the Gemma-fallback path of `/listen` with a stub Ollama that
//! returns `convert { value: 200, from_unit: "grams", to_unit: "ounces" }`
//! and asserts the deterministic backend's alias normalisation, the numeric
//! result, and the one-decimal spoken template.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::maths::units::{convert, normalise_unit};
use serde_json::{json, Value};
use tower::util::ServiceExt;

// spec: maths-and-conversions/convert-200-grams-to-ounces
#[tokio::test]
async fn convert_200_grams_to_ounces_normalises_aliases_and_speaks_one_decimal() {
    // THEN the backend normalises "grams" to g and "ounces" to oz.
    assert_eq!(normalise_unit("grams"), Some("g"));
    assert_eq!(normalise_unit("ounces"), Some("oz"));

    // AND the result is approximately 7.05 (200 / 28.3495).
    let direct = convert(200.0, "grams", "ounces", None).expect("grams -> ounces converts");
    assert!((direct - 200.0 / 28.3495).abs() < 1e-3, "got {direct}");
    assert!((direct - 7.05).abs() < 0.01, "got {direct}");

    // WHEN the skill evaluates Convert { 200, "grams", "ounces" }.
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "convert",
        json!({
            "value": 200,
            "from_unit": "grams",
            "to_unit": "ounces",
            "heard_text": "convert 200 grams to ounces"
        }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    let app = router(state);
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-maths-convert-grams-oz",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.expect("body");
    let parsed: Value = serde_json::from_slice(&body).expect("json body");
    assert_eq!(parsed["result"]["state"], json!("ok"), "body: {parsed}");
    let result = parsed["result"]["result"].as_f64().expect("numeric result");
    assert!((result - 7.05).abs() < 0.01, "got {result}");

    // AND the spoken response carries the result rounded to one decimal place.
    let spoken = parsed["result"]["spoken"].as_str().expect("spoken prose");
    assert!(spoken.starts_with("200 "), "spoken: {spoken}");
    assert!(spoken.contains(" is 7.1 "), "spoken: {spoken}");
    assert!(!spoken.contains("7.05"), "spoken unrounded: {spoken}");
}
