//! Retry and model-fallback tests for `WeatherClient::fetch`: the
//! retry-once policy (weather-skill-followups §3), and
//! (.scratch/weather-non-swiss-location/01) the fallback when open-meteo
//! answers the pinned request with a "No data is available for this
//! location" 400 outside the ICON-CH2 domain and `fetch` re-asks without
//! `models=`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use serde_json::json;

use super::tests::canned_today_with_hourly;
use super::{Horizon, WeatherClient};

const NO_DATA: &str = r#"{"error":true,"reason":"No data is available for this location"}"#;

fn five_days() -> String {
    json!({
        "daily": {
            "time": ["2026-10-23", "2026-10-24", "2026-10-25", "2026-10-26", "2026-10-27"],
            "temperature_2m_max": [24.0, 23.0, 22.0, 21.0, 20.0],
            "temperature_2m_min": [12.0, 11.0, 10.0, 9.0, 8.0],
            "precipitation_sum": [0.0, 0.0, 1.0, 0.0, 0.0],
            "weather_code": [1, 2, 61, 3, 0]
        }
    })
    .to_string()
}

/// Mock open-meteo whose answer depends on whether the request pins a
/// model. Records every query string in arrival order.
async fn spawn(pinned: Reply, unpinned: Reply) -> (String, Arc<Mutex<Vec<String>>>) {
    spawn_seq(vec![pinned], vec![unpinned]).await
}

type Reply = (StatusCode, String);

/// Like `spawn`, but each branch answers its replies in order, repeating
/// the last one once exhausted.
async fn spawn_seq(pinned: Vec<Reply>, unpinned: Vec<Reply>) -> (String, Arc<Mutex<Vec<String>>>) {
    let queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let tracked = queries.clone();
    let seqs = Arc::new(Mutex::new((pinned, unpinned)));
    let router = Router::new().route(
        "/v1/forecast",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let tracked = tracked.clone();
            let seqs = seqs.clone();
            async move {
                let q = req.uri().query().unwrap_or("").to_string();
                let (status, body) = {
                    let mut g = seqs.lock().unwrap();
                    let seq = if q.contains("models=") {
                        &mut g.0
                    } else {
                        &mut g.1
                    };
                    if seq.len() > 1 {
                        seq.remove(0)
                    } else {
                        seq[0].clone()
                    }
                };
                tracked.lock().unwrap().push(q);
                (status, [("content-type", "application/json")], body).into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), queries)
}

fn pinned(q: &str) -> bool {
    q.contains("models=meteoswiss_icon_ch2")
}

#[tokio::test]
async fn outside_icon_ch2_domain_refetches_once_without_models() {
    let (base, queries) = spawn(
        (StatusCode::BAD_REQUEST, NO_DATA.to_string()),
        (StatusCode::OK, five_days()),
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    let f = client
        .fetch(40.4165, -3.7026, Horizon::ThisWeek, "Madrid")
        .await
        .expect("no-data 400 must fall back to the default model");

    // Default model has a long horizon: all five days come back.
    assert_eq!(f.days.len(), 5);
    let qs = queries.lock().unwrap().clone();
    assert_eq!(
        qs.len(),
        2,
        "pinned once (no same-URL retry), unpinned once; got {qs:?}"
    );
    assert!(
        pinned(&qs[0]),
        "first request must pin ICON-CH2; got {}",
        qs[0]
    );
    assert_eq!(
        qs[1],
        qs[0].replace("&models=meteoswiss_icon_ch2", ""),
        "fallback URL = pinned URL minus exactly the models parameter"
    );
    assert!(
        !qs[1].contains("models="),
        "fallback must drop models= entirely; got {}",
        qs[1]
    );
}

#[tokio::test]
async fn a_400_with_another_reason_does_not_fall_back() {
    let other = r#"{"error":true,"reason":"Parameter 'daily' is invalid"}"#;
    let (base, queries) = spawn(
        (StatusCode::BAD_REQUEST, other.to_string()),
        (StatusCode::OK, five_days()),
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    let err = client
        .fetch(46.0, 8.0, Horizon::ThisWeek, "Zürich")
        .await
        .unwrap_err();

    assert!(format!("{err:#}").contains("is invalid"), "got: {err:#}");
    let qs = queries.lock().unwrap().clone();
    assert_eq!(
        qs.len(),
        2,
        "existing retry-once on the pinned URL; got {qs:?}"
    );
    assert!(
        qs.iter().all(|q| pinned(q)),
        "no unpinned request; got {qs:?}"
    );
}

#[tokio::test]
async fn a_500_on_the_pinned_request_does_not_fall_back() {
    let (base, queries) = spawn(
        (StatusCode::INTERNAL_SERVER_ERROR, NO_DATA.to_string()),
        (StatusCode::OK, five_days()),
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    client
        .fetch(46.0, 8.0, Horizon::ThisWeek, "Zürich")
        .await
        .expect_err("a 500 is not a domain miss, even with the no-data text");

    let qs = queries.lock().unwrap().clone();
    assert_eq!(
        qs.len(),
        2,
        "existing retry-once on the pinned URL; got {qs:?}"
    );
    assert!(
        qs.iter().all(|q| pinned(q)),
        "no unpinned request; got {qs:?}"
    );
}

#[tokio::test]
async fn unpinned_fallback_failing_twice_surfaces_its_error() {
    let (base, queries) = spawn(
        (StatusCode::BAD_REQUEST, NO_DATA.to_string()),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "default model down".to_string(),
        ),
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    let err = client
        .fetch(40.4165, -3.7026, Horizon::ThisWeek, "Madrid")
        .await
        .unwrap_err();

    let chain = format!("{err:#}");
    assert!(chain.contains("default model down"), "got: {chain}");
    let qs = queries.lock().unwrap().clone();
    assert_eq!(qs.len(), 3, "pinned once, unpinned twice; got {qs:?}");
    assert!(pinned(&qs[0]));
    assert!(qs[1..].iter().all(|q| !q.contains("models=")), "got {qs:?}");
}

#[tokio::test]
async fn swiss_location_is_served_by_one_pinned_request() {
    let (base, queries) = spawn(
        (StatusCode::OK, five_days()),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "must not be asked".to_string(),
        ),
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    client
        .fetch(47.0, 8.0, Horizon::ThisWeek, "Zürich")
        .await
        .expect("pinned happy path");

    let qs = queries.lock().unwrap().clone();
    assert_eq!(qs.len(), 1, "got {qs:?}");
    assert!(pinned(&qs[0]));
}

/// §3.4: first attempt 503, second attempt 200 → `Ok(Forecast)` with
/// no spurious WARN. The retry loop in `fetch` swallows the first
/// failure silently.
#[tokio::test]
async fn first_attempt_503_then_second_attempt_200_succeeds() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_router = attempts.clone();
    let router = Router::new().route(
        "/v1/forecast",
        get(move || {
            let attempts = attempts_router.clone();
            async move {
                let n = attempts.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    return (
                        axum::http::StatusCode::SERVICE_UNAVAILABLE,
                        [("content-type", "text/plain")],
                        "transient".to_string(),
                    )
                        .into_response();
                }
                (
                    axum::http::StatusCode::OK,
                    [("content-type", "application/json")],
                    canned_today_with_hourly().to_string(),
                )
                    .into_response()
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{}", addr);

    let client = WeatherClient::with_base_url(base).unwrap();
    let f = client
        .fetch(47.0, 8.0, Horizon::Today, "Zürich")
        .await
        .expect("retry should rescue a single transient");
    assert_eq!(f.horizon, "today");
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "fetch must make exactly two attempts on a single transient"
    );
}

/// §3.5: two consecutive failures → error propagated unchanged.
#[tokio::test]
async fn two_consecutive_failures_propagate_error() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_router = attempts.clone();
    let router = Router::new().route(
        "/v1/forecast",
        get(move || {
            let attempts = attempts_router.clone();
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    [("content-type", "text/plain")],
                    "still down",
                )
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{}", addr);

    let client = WeatherClient::with_base_url(base).unwrap();
    let err = client
        .fetch(47.0, 8.0, Horizon::Today, "Zürich")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("open-meteo returned"));
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "fetch must attempt exactly twice and then surface the failure"
    );
}

fn no_data() -> Reply {
    (StatusCode::BAD_REQUEST, NO_DATA.to_string())
}

#[tokio::test]
async fn no_data_on_the_pinned_retry_still_falls_back() {
    let (base, queries) = spawn_seq(
        vec![
            (StatusCode::SERVICE_UNAVAILABLE, "blip".to_string()),
            no_data(),
        ],
        vec![(StatusCode::OK, five_days())],
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    client
        .fetch(40.4165, -3.7026, Horizon::ThisWeek, "Madrid")
        .await
        .expect("transient then no-data must fall back");

    let qs = queries.lock().unwrap().clone();
    assert_eq!(qs.len(), 3, "got {qs:?}");
    assert!(pinned(&qs[0]) && pinned(&qs[1]), "got {qs:?}");
    assert!(!qs[2].contains("models="), "got {qs:?}");
}

#[tokio::test]
async fn unpinned_fallback_is_retried_once() {
    let (base, queries) = spawn_seq(
        vec![no_data()],
        vec![
            (StatusCode::SERVICE_UNAVAILABLE, "blip".to_string()),
            (StatusCode::OK, five_days()),
        ],
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    client
        .fetch(40.4165, -3.7026, Horizon::ThisWeek, "Madrid")
        .await
        .expect("retry-once applies to the fallback request");

    let qs = queries.lock().unwrap().clone();
    assert_eq!(qs.len(), 3, "pinned, unpinned, unpinned; got {qs:?}");
    assert!(pinned(&qs[0]));
    assert!(qs[1..].iter().all(|q| !q.contains("models=")), "got {qs:?}");
}

#[tokio::test]
async fn outside_domain_coordinates_are_memoised_per_client() {
    let (base, queries) = spawn(no_data(), (StatusCode::OK, five_days())).await;
    let client = WeatherClient::with_base_url(base).unwrap();

    for _ in 0..2 {
        client
            .fetch(40.4165, -3.7026, Horizon::ThisWeek, "Madrid")
            .await
            .expect("Madrid forecast");
    }

    let qs = queries.lock().unwrap().clone();
    assert_eq!(qs.len(), 3, "pinned once, then unpinned twice; got {qs:?}");
    assert!(pinned(&qs[0]));
    assert!(qs[1..].iter().all(|q| !q.contains("models=")), "got {qs:?}");
}

#[tokio::test]
async fn swiss_coordinates_are_never_memoised() {
    let (base, queries) = spawn(
        (StatusCode::OK, five_days()),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "must not be asked".to_string(),
        ),
    )
    .await;
    let client = WeatherClient::with_base_url(base).unwrap();

    for _ in 0..2 {
        client
            .fetch(47.0, 8.0, Horizon::ThisWeek, "Zürich")
            .await
            .expect("pinned happy path");
    }

    let qs = queries.lock().unwrap().clone();
    assert_eq!(qs.len(), 2, "got {qs:?}");
    assert!(qs.iter().all(|q| pinned(q)), "got {qs:?}");
}
