//! Weather skill envelope for a default-location query: a
//! `weather_query(horizon="today")` with no `location` argument records the
//! household default name both in `result.location` and in
//! `activation_args.location` (which the activation writer persists as
//! `intent.args.location`).

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

const PROSE: &str = "In Küsnacht today, mostly sunny with a high of 18 degrees and a low of 9.";

/// Poll (bounded) until the activation writer lands a `<stem>.json`
/// file under `dir`, then return the parsed record.
async fn await_activation_record(dir: &std::path::Path) -> Value {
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
        assert!(
            std::time::Instant::now() < deadline,
            "activation record never written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

// spec: weather-forecast/default-location-query-envelope-is-unchanged
#[tokio::test]
async fn default_location_weather_query_records_default_name_in_result_and_activation_args() {
    let _guard = env_guard();
    let open_meteo = spawn_open_meteo_stub().await;
    // The stubbed tool call carries only `horizon` + `heard_text`: no
    // `location` field, so the default-location path is taken.
    let (ollama, _calls) = spawn_weather_ollama_stub("today", PROSE).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-weather-default-loc",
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
    let body: Value = serde_json::from_slice(&bytes).expect("listen json");

    // The query succeeded ...
    assert_eq!(body["tool"], json!("weather_query"), "body: {body}");
    assert_eq!(body["result"]["state"], json!("ok"), "body: {body}");
    assert_eq!(body["result"]["horizon"], json!("today"), "body: {body}");
    // ... result.location is the preferences default ...
    assert_eq!(body["result"]["location"], json!("Küsnacht"), "body: {body}");

    // ... and activation_args.location is the default name too.
    let record = await_activation_record(tmp.path()).await;
    assert_eq!(record["intent"]["command"], json!("weather_query"));
    assert_eq!(record["intent"]["args"]["horizon"], json!("today"));
    assert_eq!(record["intent"]["args"]["location"], json!("Küsnacht"));

    std::env::remove_var("OLLAMA_BASE_URL");
    std::env::remove_var("RADIOBOX_WEATHER_NOW_HHMM");
}
