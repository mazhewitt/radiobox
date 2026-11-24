//! Weather client horizon behaviour, end to end against a stub open-meteo:
//! the request URL each intraday horizon builds and the `Forecast` it parses
//! back (day count, current weather, hourly length and Tomorrow slicing).

use std::sync::{Arc, Mutex};

use axum::{routing::get, Json, Router};
use radiobox_orchestrator::weather_client::{Horizon, WeatherClient};
use serde_json::{json, Value};

const HOURLY_PARAM: &str = "hourly=temperature_2m,precipitation,weather_code,apparent_temperature";

async fn spawn_open_meteo(body: Value) -> (String, Arc<Mutex<Option<String>>>) {
    let captured: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = Arc::new(body);
    let cap = captured.clone();
    let router = Router::new().route(
        "/v1/forecast",
        get(move |req: axum::http::Request<axum::body::Body>| {
            let body = body.clone();
            let cap = cap.clone();
            async move {
                *cap.lock().unwrap() = Some(req.uri().query().unwrap_or("").to_string());
                Json((*body).clone())
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), captured)
}

fn hours(date: &str) -> Vec<String> {
    (0..24).map(|h| format!("{date}T{h:02}:00")).collect()
}

fn body(dates: &[&str]) -> Value {
    let n = dates.len();
    let hourly: Vec<String> = dates.iter().flat_map(|d| hours(d)).collect();
    let h = hourly.len();
    json!({
        "daily": {
            "time": dates,
            "temperature_2m_max": vec![18.5; n],
            "temperature_2m_min": vec![9.1; n],
            "precipitation_sum": vec![0.0; n],
            "weather_code": vec![1u32; n]
        },
        "current_weather": { "time": "2026-05-12T15:00", "temperature": 16.4, "weathercode": 2 },
        "hourly": {
            "time": hourly,
            "temperature_2m": vec![12.0; h],
            "precipitation": vec![0.0; h],
            "weather_code": vec![1u32; h],
            "apparent_temperature": vec![11.5; h]
        }
    })
}

// spec: weather-forecast/today-horizon-requests-one-forecast-day-with-hourly-and-current-weather
#[tokio::test]
async fn today_horizon_requests_one_day_with_current_and_full_hourly_params() {
    let (base, captured) = spawn_open_meteo(body(&["2026-05-12"])).await;
    let client = WeatherClient::with_base_url(base).unwrap();
    let f = client.fetch(51.5, -0.12, Horizon::Today, "London").await.unwrap();

    let qs = captured.lock().unwrap().clone().expect("request captured");
    assert!(qs.contains("forecast_days=1"), "query: {qs}");
    assert!(qs.contains("current_weather=true"), "query: {qs}");
    assert!(qs.contains(HOURLY_PARAM), "query: {qs}");

    assert_eq!(f.days.len(), 1);
    assert!(f.current.is_some());
    let hourly = f.hourly.expect("hourly present");
    assert_eq!(hourly.time.len(), 24);
}

// spec: weather-forecast/tomorrow-horizon-requests-two-days-with-hourly-and-the-hourly-is-sliced-to-tomorrow
#[tokio::test]
async fn tomorrow_horizon_requests_two_days_and_slices_hourly_to_tomorrow() {
    let (base, captured) = spawn_open_meteo(body(&["2026-05-12", "2026-05-13"])).await;
    let client = WeatherClient::with_base_url(base).unwrap();
    let f = client.fetch(51.5, -0.12, Horizon::Tomorrow, "London").await.unwrap();

    let qs = captured.lock().unwrap().clone().expect("request captured");
    assert!(qs.contains("forecast_days=2"), "query: {qs}");
    assert!(qs.contains("current_weather=true"), "query: {qs}");
    assert!(qs.contains(HOURLY_PARAM), "query: {qs}");

    assert_eq!(f.days.len(), 1);
    assert_eq!(f.days[0].date, "2026-05-13");
    let hourly = f.hourly.expect("hourly present");
    assert_eq!(hourly.time.len(), 24);
    assert_eq!(hourly.temperature_2m.len(), 24);
    assert_eq!(hourly.apparent_temperature.len(), 24);
    assert!(
        hourly.time.iter().all(|t| t.starts_with("2026-05-13T")),
        "hourly not sliced to tomorrow: {:?}",
        hourly.time
    );
}
