//! Weather forecast — the household default location from preferences
//! is pre-seeded into the `Geocoder` cache when `ServerState` is built,
//! so a `weather_query` naming the default location never reaches the
//! geocoding API.

mod http_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::weather_client::GeocodeHit;
use serde_json::{json, Value};

/// Geocoding stub that answers every request with a far-away hit and
/// counts how many requests reached it.
async fn spawn_counting_geocoder() -> (TestServer, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let router = Router::new().fallback(move || {
        let hits = hits_clone.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            Json(json!({
                "results": [{
                    "name": "Elsewhere",
                    "latitude": 1.0,
                    "longitude": 2.0,
                    "country_code": "CH"
                }]
            }))
        }
    });
    (spawn_server(router).await, hits)
}

/// Ollama stub whose tool-selection branch calls `weather_query` with
/// `location = "Küsnacht"`; the prose branch returns fixed text.
async fn spawn_ollama_weather_for_kusnacht() -> TestServer {
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(|Json(body): Json<Value>| async move {
                if body.get("tools").is_some() {
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "weather_query",
                                    "arguments": {
                                        "horizon": "today",
                                        "location": "Küsnacht",
                                        "heard_text": "what's the weather in Küsnacht"
                                    }
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                } else {
                    Json(json!({
                        "message": { "role": "assistant", "content": "Sunny in Küsnacht." },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    spawn_server(router).await
}

// spec: weather-forecast/default-location-is-pre-seeded-into-the-geocoder-cache
#[tokio::test]
async fn server_state_primes_geocoder_with_default_location_and_skips_http() {
    let _guard = env_guard();
    let (geocoder, geocoder_hits) = spawn_counting_geocoder().await;
    let (open_meteo, captured_qs) = spawn_open_meteo_stub_capturing().await;
    let ollama = spawn_ollama_weather_for_kusnacht().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let prefs_path =
        std::env::temp_dir().join(format!("rb-prefs-kusnacht-{}.json", uuid::Uuid::new_v4()));
    let prefs_body = json!({
        "version": 1,
        "weather": {
            "location": { "name": "Küsnacht", "lat": 47.31805, "lon": 8.58401 }
        }
    });
    std::fs::write(&prefs_path, serde_json::to_string(&prefs_body).unwrap())
        .expect("write prefs file");

    let mut cfg = test_config();
    cfg.subsystems.open_meteo_base_url = open_meteo.base_url.clone();
    cfg.subsystems.open_meteo_geocoding_base_url = geocoder.base_url.clone();
    cfg.preferences_path = prefs_path.clone();

    let state = ServerState::new(cfg).expect("server state");

    // THEN: the cache holds "küsnacht" → (47.31805, 8.58401, "Küsnacht").
    let hit = state
        .geocoder
        .resolve("küsnacht")
        .await
        .expect("resolve ok")
        .expect("default location cached");
    assert_eq!(
        hit,
        GeocodeHit {
            lat: 47.31805,
            lon: 8.58401,
            canonical_name: "Küsnacht".into(),
        }
    );
    assert_eq!(geocoder_hits.load(Ordering::SeqCst), 0, "cache lookup hit HTTP");

    // AND: weather_query(location="Küsnacht") issues no geocoder request.
    let app = router(state);
    let (status, body) = post_say_text(app, "what's the weather in Küsnacht").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["tool"], Value::String("weather_query".into()));
    assert_eq!(body["result"]["location"], Value::String("Küsnacht".into()));
    let qs = captured_qs
        .lock()
        .expect("query string lock")
        .clone()
        .expect("open-meteo stub should have recorded a request");
    assert!(qs.contains("latitude=47.31805"), "qs missing Küsnacht lat: {qs}");
    assert!(qs.contains("longitude=8.58401"), "qs missing Küsnacht lon: {qs}");
    assert_eq!(
        geocoder_hits.load(Ordering::SeqCst),
        0,
        "weather_query for the default location must not call the geocoder"
    );

    let _ = std::fs::remove_file(&prefs_path);
}
