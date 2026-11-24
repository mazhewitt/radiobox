//! Activations-buffer coverage for the weather skill (§3 of the
//! 2026-05-13-weather-skill change). Drives `/listen` with capture
//! enabled, asserts the activation record carries the expected
//! per-skill intent fields. Covers the
//! [activations-buffer "Weather LLM record carries per-skill intent"
//! scenario](../../../openspec/changes/2026-05-13-weather-skill/specs/activations-buffer/spec.md).
//!
//! Note: `/say` doesn't write activation records — only `/listen` does
//! — so these tests use `/listen` with fake-WAV bytes and ASR disabled
//! (`test_config()` default). The orchestrator sends the bytes to
//! Gemma; the stub returns a `weather_query` tool call; dispatch
//! routes through `weather::dispatch_weather`.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tower::util::ServiceExt;

const PROSE: &str = "In Küsnacht today, mostly sunny with a high of 18 degrees and a low of 9.";

/// Spin briefly until the activation writer's spawned task lands a
/// `<stem>.json` file under `dir`. Returns the stem.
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

// spec: activations-buffer/weather-llm-record-carries-per-skill-intent
#[tokio::test]
async fn weather_listen_writes_activation_record_with_per_skill_intent() {
    let _guard = env_guard();
    let open_meteo = spawn_open_meteo_stub().await;
    let (ollama, _calls) = spawn_weather_ollama_stub("today", PROSE).await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    // Pin "now" to midday so the late-evening Today→Tomorrow
    // fall-through (weather-skill-followups §6.4) never fires while this
    // suite runs at arbitrary clock times.
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);

    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-weather-act",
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
    let json_path = tmp.path().join(format!("{stem}.json"));
    let json_bytes = tokio::fs::read(&json_path).await.expect("read json");
    let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");

    assert_eq!(parsed["schema"], json!("radiobox.activation/v1"));
    // intent.skill is the *functional* skill set via
    // `attributed_skill`, not the dispatching slot ("llm_fallthrough").
    assert_eq!(parsed["intent"]["skill"], json!("weather"));
    // intent.via = "llm" because Gemma picked the tool. The subsequent
    // ollama::chat_text prose-composition call (no `tools` array) does
    // NOT re-promote or re-write `intent.via` — `via` describes how
    // the command was selected, not whether an LLM was involved
    // anywhere in the turn. (Covers §3.3.)
    assert_eq!(parsed["intent"]["via"], json!("llm"));
    assert_eq!(parsed["intent"]["command"], json!("weather_query"));
    assert_eq!(parsed["intent"]["args"]["horizon"], json!("today"));
    assert_eq!(parsed["intent"]["args"]["location"], json!("Küsnacht"));
    assert_eq!(parsed["outcome"], json!("success"));
}

// spec: weather-forecast/open-meteo-5xx-is-treated-as-fetch-failure
#[tokio::test]
async fn weather_open_meteo_500_speaks_template_and_records_fetch_failed_error() {
    // open-meteo answers HTTP 500 → fetch_failed branch. The user hears
    // the error template (no Gemma prose call), and the persisted
    // activation record is a non-success outcome whose `error` names
    // `fetch_failed`, so tooling can tell it from a served forecast.
    let _guard = env_guard();
    let (ollama, calls) = spawn_weather_ollama_stub("today", "unused").await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");
    let open_meteo = spawn_open_meteo_500().await;
    let (piper, spoken_texts) = spawn_piper_capturing_text().await;
    let (satellite, _satellite_calls) = spawn_canned_satellite().await;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);

    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-weather-fetch-fail",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let template = "I couldn't reach the weather service for Küsnacht just now.";
    let spoken = spoken_texts.lock().expect("piper texts").clone();
    assert!(
        spoken.iter().any(|t| t == template),
        "error template spoken: {spoken:?}"
    );
    assert_eq!(calls.lock().expect("ollama calls").prose, 0, "no Gemma prose call");

    let stem = await_activation_stem(tmp.path()).await;
    let json_path = tmp.path().join(format!("{stem}.json"));
    let json_bytes = tokio::fs::read(&json_path).await.expect("read json");
    let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");

    assert_eq!(parsed["intent"]["skill"], json!("weather"));
    assert_eq!(parsed["intent"]["via"], json!("llm"));
    assert_eq!(parsed["intent"]["command"], json!("weather_query"));
    assert_eq!(parsed["intent"]["args"]["horizon"], json!("today"));
    assert_eq!(parsed["intent"]["args"]["location"], json!("Küsnacht"));
    assert_eq!(parsed["outcome"], json!("error"), "record: {parsed}");
    let err = parsed["error"].as_str().unwrap_or_default();
    assert!(err.contains("fetch_failed"), "error names fetch_failed: {parsed}");
}

/// Ollama stub whose tool-selection branch asks for the weather in
/// `Lugano` (so the geocoder runs); the prose branch is never expected.
async fn spawn_weather_ollama_stub_lugano() -> TestServer {
    use axum::routing::{get, post};
    let router = axum::Router::new()
        .route(
            "/api/tags",
            get(|| async { axum::Json(json!({ "models": [] })) }),
        )
        .route(
            "/api/chat",
            post(|axum::Json(_body): axum::Json<Value>| async move {
                axum::Json(json!({
                    "message": {
                        "role": "assistant",
                        "tool_calls": [{
                            "function": {
                                "name": "weather_query",
                                "arguments": {
                                    "horizon": "today",
                                    "location": "Lugano",
                                    "heard_text": "what's the weather in Lugano"
                                }
                            }
                        }]
                    },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
    spawn_server(router).await
}

/// Geocoding API stub whose `/v1/search` always answers HTTP 503.
async fn spawn_geocoder_503() -> TestServer {
    let router = axum::Router::new().route(
        "/v1/search",
        axum::routing::get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "upstream down") }),
    );
    spawn_server(router).await
}

/// A geocoder outage is a weather failure state like `fetch_failed`:
/// the user hears the not-found template, but the persisted activation
/// record is a non-success outcome whose `error` names `geocode_failed`.
#[tokio::test]
async fn weather_geocoder_503_records_error_outcome_naming_geocode_failed() {
    let _guard = env_guard();
    let ollama = spawn_weather_ollama_stub_lugano().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");
    let geocoder = spawn_geocoder_503().await;
    let open_meteo = spawn_open_meteo_stub().await;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    cfg.subsystems.open_meteo_geocoding_base_url = geocoder.base_url.clone();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;

    let state = ServerState::new(cfg).expect("server state");
    let app = router(state);
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-weather-geo-503",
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
    let json_path = tmp.path().join(format!("{stem}.json"));
    let json_bytes = tokio::fs::read(&json_path).await.expect("read json");
    let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");

    assert_eq!(parsed["intent"]["skill"], json!("weather"));
    assert_eq!(parsed["intent"]["args"]["location"], json!("Lugano"));
    assert_eq!(parsed["outcome"], json!("error"), "record: {parsed}");
    let err = parsed["error"].as_str().unwrap_or_default();
    assert!(err.starts_with("geocode_failed: "), "error names geocode_failed + cause: {parsed}");
    assert!(err.contains("503"), "error carries the geocoder cause: {parsed}");
}
