//! Mock HTTP servers used by the weather skill's channel-dispatch tests:
//! a satellite that records `/play-canned` ids, open-meteo endpoints that
//! count or capture their query strings, and a geocoder — plus the canned
//! response bodies they serve.

use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub(super) async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// Mock satellite: `/play-canned/:id` returns 202 and records the id
/// in a shared vec. `/cancel-ack` returns 202 (used by Piper-fallback
/// path in `speak_for_voice`).
pub(super) async fn spawn_satellite_202() -> (String, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = calls.clone();
    let router = Router::new()
        .route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let tracked = tracked.clone();
                    async move {
                        tracked.lock().unwrap().push(id);
                        axum::http::StatusCode::ACCEPTED
                    }
                },
            ),
        )
        .route(
            "/cancel-ack",
            post(|| async { axum::http::StatusCode::ACCEPTED }),
        );
    (spawn(router).await, calls)
}

/// Satellite where `/play-canned/:id` returns 404 — exercises §5.5
/// "satellite 404 on interstitial doesn't block the fetch".
pub(super) async fn spawn_satellite_404() -> (String, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = calls.clone();
    let router = Router::new()
        .route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let tracked = tracked.clone();
                    async move {
                        tracked.lock().unwrap().push(id);
                        axum::http::StatusCode::NOT_FOUND
                    }
                },
            ),
        )
        .route(
            "/cancel-ack",
            post(|| async { axum::http::StatusCode::ACCEPTED }),
        );
    (spawn(router).await, calls)
}

/// Mock open-meteo: serves a fixed body and records the query string.
pub(super) async fn spawn_open_meteo(body: Value) -> (String, Arc<Mutex<usize>>) {
    let count = Arc::new(Mutex::new(0usize));
    let tracked = count.clone();
    let body = Arc::new(body);
    let router = Router::new().route(
        "/v1/forecast",
        get(move || {
            let body = body.clone();
            let tracked = tracked.clone();
            async move {
                *tracked.lock().unwrap() += 1;
                Json((*body).clone())
            }
        }),
    );
    (spawn(router).await, count)
}

pub(super) fn canned_today_body() -> Value {
    let hours: Vec<String> = (0..24).map(|h| format!("2026-05-12T{:02}:00", h)).collect();
    json!({
        "daily": {
            "time": ["2026-05-12"],
            "temperature_2m_max": [18.5],
            "temperature_2m_min": [9.1],
            "precipitation_sum": [0.0],
            "weather_code": [1]
        },
        "current_weather": {
            "time": "2026-05-12T15:00",
            "temperature": 16.4,
            "weathercode": 2
        },
        "hourly": {
            "time": hours,
            "temperature_2m": vec![12.0; 24],
            "precipitation": vec![0.0; 24],
            "weather_code": vec![1u32; 24],
            "apparent_temperature": vec![11.5; 24]
        }
    })
}

/// Mock geocoder: serves a fixed JSON body and records each request's
/// query string into the returned Vec.
pub(super) async fn spawn_geocoder(body: Value) -> (String, Arc<Mutex<Vec<String>>>) {
    let queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = queries.clone();
    let body = Arc::new(body);
    let router = Router::new().route(
        "/v1/search",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let body = body.clone();
            let tracked = tracked.clone();
            async move {
                tracked
                    .lock()
                    .unwrap()
                    .push(req.uri().query().unwrap_or("").to_string());
                Json((*body).clone())
            }
        }),
    );
    (spawn(router).await, queries)
}

/// Mock open-meteo that records each request's query string (rather than
/// just counting calls). Used by tests that need to assert on lat/lon in
/// the URL.
pub(super) async fn spawn_open_meteo_capturing(body: Value) -> (String, Arc<Mutex<Vec<String>>>) {
    let queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = queries.clone();
    let body = Arc::new(body);
    let router = Router::new().route(
        "/v1/forecast",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let body = body.clone();
            let tracked = tracked.clone();
            async move {
                tracked
                    .lock()
                    .unwrap()
                    .push(req.uri().query().unwrap_or("").to_string());
                Json((*body).clone())
            }
        }),
    );
    (spawn(router).await, queries)
}

pub(super) fn geocode_flims_body() -> Value {
    json!({"results": [
        {"name": "Flims", "country_code": "CH", "latitude": 46.83705, "longitude": 9.28458}
    ]})
}

pub(super) fn geocode_empty_body() -> Value {
    json!({"results": []})
}

/// Mock open-meteo for a location outside the ICON-CH2 domain: a request
/// pinning `models=` gets open-meteo's no-data 400, an unpinned one gets
/// `body`. Records each query string.
pub(super) async fn spawn_open_meteo_outside_icon_ch2(
    body: Value,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = queries.clone();
    let body = Arc::new(body);
    let router = Router::new().route(
        "/v1/forecast",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let body = body.clone();
            let tracked = tracked.clone();
            async move {
                let q = req.uri().query().unwrap_or("").to_string();
                let pinned = q.contains("models=");
                tracked.lock().unwrap().push(q);
                if pinned {
                    let no_data = json!({"error": true,
                        "reason": "No data is available for this location"});
                    (axum::http::StatusCode::BAD_REQUEST, Json(no_data))
                } else {
                    (axum::http::StatusCode::OK, Json((*body).clone()))
                }
            }
        }),
    );
    (spawn(router).await, queries)
}

/// Piper stub: records every `/speak` text, answers success.
pub(super) async fn spawn_piper() -> (String, Arc<Mutex<Vec<String>>>) {
    let spoken = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = spoken.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                let text = body["text"].as_str().unwrap_or_default().to_string();
                let chars = text.chars().count();
                tracked.lock().unwrap().push(text);
                Json(json!({
                    "success": true, "duration_ms": 1, "audio_out": "test",
                    "voice": "test", "chars": chars
                }))
            }
        }),
    );
    (spawn(router).await, spoken)
}
