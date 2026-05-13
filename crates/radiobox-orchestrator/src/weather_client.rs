//! Open-meteo forecast client (configured to prefer the MeteoSwiss
//! ICON-CH model for Swiss locations).
//!
//! Open-meteo is a free public weather API with no key required. We ask it
//! to use the MeteoSwiss `meteoswiss_icon_ch2` model. The skill always
//! runs in the root netns (no UK VPN), so this client doesn't go
//! through the SOCKS proxy or the resolver.
//!
//! Note on model selection: open-meteo's multi-model request shape
//! (`models=a,b`) does NOT mean "use a, fall back to b" — it returns
//! both models' fields side-by-side as model-suffixed columns
//! (`temperature_2m_max_meteoswiss_icon_ch1`, etc.). That breaks the
//! un-suffixed deserialiser. We request exactly one model. If
//! meteoswiss_icon_ch2 is ever unavailable, the response shape changes
//! and `fetch` errors out — the orchestrator's existing fetch-failure
//! path speaks the error template.

use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::debug;

const DEFAULT_BASE_URL: &str = "https://api.open-meteo.com";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Horizon {
    Today,
    Tomorrow,
    ThisWeek,
}

impl Horizon {
    /// How many forecast days to request from open-meteo. Tomorrow needs
    /// 2 days (today + tomorrow) so the skill can pick day index 1.
    fn forecast_days(self) -> u32 {
        match self {
            Horizon::Today => 1,
            Horizon::Tomorrow => 2,
            Horizon::ThisWeek => 5,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Horizon::Today => "today",
            Horizon::Tomorrow => "tomorrow",
            Horizon::ThisWeek => "this_week",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DayForecast {
    pub date: String,
    pub temp_max_c: f64,
    pub temp_min_c: f64,
    pub precipitation_mm: f64,
    pub weather_code: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Forecast {
    pub horizon: &'static str,
    pub location_name: String,
    pub days: Vec<DayForecast>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoResponse {
    daily: OpenMeteoDaily,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoDaily {
    time: Vec<String>,
    temperature_2m_max: Vec<f64>,
    temperature_2m_min: Vec<f64>,
    precipitation_sum: Vec<f64>,
    weather_code: Vec<u32>,
}

pub struct WeatherClient {
    http: reqwest::Client,
    base_url: String,
}

impl WeatherClient {
    /// New client with a 3-second hard timeout. The orchestrator can't
    /// afford to block longer — see latency budget in the plan: the user
    /// is waiting for a spoken reply.
    ///
    /// The base URL defaults to open-meteo's public API; integration tests
    /// override it via `OPEN_METEO_BASE_URL`, mirroring the
    /// `OLLAMA_BASE_URL` convention used for the voice client.
    pub fn new() -> Result<Self> {
        let base_url = std::env::var("OPEN_METEO_BASE_URL")
            .unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        Self::with_base_url(base_url)
    }

    pub fn with_base_url(base_url: String) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .context("building weather http client")?;
        Ok(Self { http, base_url })
    }

    pub async fn fetch(
        &self,
        lat: f64,
        lon: f64,
        horizon: Horizon,
        location_name: &str,
    ) -> Result<Forecast> {
        // Single MeteoSwiss model. open-meteo renamed `icon_ch2` →
        // `meteoswiss_icon_ch2` around 2026-05 (verified on UTM
        // 2026-05-13). Multi-model requests return suffixed field
        // names — see the module doc for why we stay single-model.
        let url = format!(
            "{}/v1/forecast?latitude={lat}&longitude={lon}\
             &models=meteoswiss_icon_ch2\
             &daily=temperature_2m_max,temperature_2m_min,precipitation_sum,weather_code\
             &forecast_days={days}&timezone=auto",
            self.base_url.trim_end_matches('/'),
            days = horizon.forecast_days(),
        );
        debug!(url = %url, horizon = horizon.as_str(), "weather: fetch");

        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("open-meteo returned {status}: {body}");
        }
        let parsed: OpenMeteoResponse = resp
            .json()
            .await
            .with_context(|| "decoding open-meteo response")?;

        let daily = parsed.daily;
        let n = daily.time.len();
        if daily.temperature_2m_max.len() != n
            || daily.temperature_2m_min.len() != n
            || daily.precipitation_sum.len() != n
            || daily.weather_code.len() != n
        {
            anyhow::bail!("open-meteo daily arrays have inconsistent lengths");
        }

        let mut days: Vec<DayForecast> = (0..n)
            .map(|i| DayForecast {
                date: daily.time[i].clone(),
                temp_max_c: daily.temperature_2m_max[i],
                temp_min_c: daily.temperature_2m_min[i],
                precipitation_mm: daily.precipitation_sum[i],
                weather_code: daily.weather_code[i],
            })
            .collect();

        // For "tomorrow", drop today so days[0] is the requested day.
        if matches!(horizon, Horizon::Tomorrow) && days.len() >= 2 {
            days.remove(0);
        }
        // Defensive: enforce the horizon's day count even if the server
        // returns extra entries. Real open-meteo respects `forecast_days`,
        // but the contract here is "exactly the days asked for".
        let want = match horizon {
            Horizon::Today => 1,
            Horizon::Tomorrow => 1,
            Horizon::ThisWeek => 5,
        };
        days.truncate(want);
        if days.is_empty() {
            anyhow::bail!("open-meteo returned no daily entries");
        }

        Ok(Forecast {
            horizon: horizon.as_str(),
            location_name: location_name.to_string(),
            days,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Json, Router};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    async fn spawn_open_meteo(
        body: Value,
        captured: Arc<Mutex<Option<String>>>,
    ) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = Arc::new(body);
        let router = Router::new().route(
            "/v1/forecast",
            get(move |req: axum::http::Request<axum::body::Body>| {
                let body = body.clone();
                let captured = captured.clone();
                async move {
                    let qs = req.uri().query().unwrap_or("").to_string();
                    *captured.lock().unwrap() = Some(qs);
                    Json((*body).clone())
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{}", addr)
    }

    fn canned_5day() -> Value {
        json!({
            "daily": {
                "time": [
                    "2026-05-12", "2026-05-13", "2026-05-14",
                    "2026-05-15", "2026-05-16"
                ],
                "temperature_2m_max": [18.5, 19.2, 16.0, 14.4, 17.1],
                "temperature_2m_min": [9.1, 10.3, 8.7, 7.2, 9.8],
                "precipitation_sum": [0.0, 1.2, 4.5, 6.7, 0.3],
                "weather_code": [1, 80, 61, 63, 2]
            }
        })
    }

    #[tokio::test]
    async fn today_returns_one_day_and_requests_one_forecast_day() {
        let captured = Arc::new(Mutex::new(None));
        let base = spawn_open_meteo(canned_5day(), captured.clone()).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let f = client
            .fetch(47.3769, 8.5417, Horizon::Today, "Zürich")
            .await
            .unwrap();
        assert_eq!(f.horizon, "today");
        assert_eq!(f.location_name, "Zürich");
        assert_eq!(f.days.len(), 1);
        assert_eq!(f.days[0].date, "2026-05-12");
        assert!((f.days[0].temp_max_c - 18.5).abs() < 1e-9);

        let qs = captured.lock().unwrap().clone().expect("query string");
        assert!(qs.contains("forecast_days=1"), "got: {qs}");
        assert!(qs.contains("models=meteoswiss_icon_ch2"), "got: {qs}");
        assert!(qs.contains("latitude=47.3769"), "got: {qs}");
        assert!(qs.contains("longitude=8.5417"), "got: {qs}");
    }

    #[tokio::test]
    async fn tomorrow_drops_today_and_requests_two_days() {
        let captured = Arc::new(Mutex::new(None));
        let base = spawn_open_meteo(canned_5day(), captured.clone()).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let f = client
            .fetch(47.0, 8.0, Horizon::Tomorrow, "Zürich")
            .await
            .unwrap();
        assert_eq!(f.horizon, "tomorrow");
        assert_eq!(f.days.len(), 1);
        assert_eq!(f.days[0].date, "2026-05-13");
        assert_eq!(f.days[0].weather_code, 80);

        let qs = captured.lock().unwrap().clone().expect("query string");
        assert!(qs.contains("forecast_days=2"), "got: {qs}");
    }

    #[tokio::test]
    async fn this_week_returns_five_days() {
        let captured = Arc::new(Mutex::new(None));
        let base = spawn_open_meteo(canned_5day(), captured.clone()).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let f = client
            .fetch(47.0, 8.0, Horizon::ThisWeek, "Zürich")
            .await
            .unwrap();
        assert_eq!(f.horizon, "this_week");
        assert_eq!(f.days.len(), 5);

        let qs = captured.lock().unwrap().clone().expect("query string");
        assert!(qs.contains("forecast_days=5"), "got: {qs}");
    }

    #[tokio::test]
    async fn http_error_bubbles_up() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/v1/forecast",
            get(|| async {
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "model unavailable",
                )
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
    }

    #[tokio::test]
    async fn malformed_json_errors_with_decoding_context() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/v1/forecast",
            get(|| async {
                // 200 OK with body that isn't valid JSON.
                (
                    axum::http::StatusCode::OK,
                    [("content-type", "application/json")],
                    "{not json",
                )
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let base = format!("http://{}", addr);

        let client = WeatherClient::with_base_url(base).unwrap();
        let err = client
            .fetch(47.0, 8.0, Horizon::Today, "Zürich")
            .await
            .unwrap_err();
        let chain = format!("{err:#}");
        assert!(
            chain.contains("decoding open-meteo response"),
            "expected the decoding-context wrapper in the error chain; got: {chain}"
        );
    }

    #[tokio::test]
    async fn array_length_mismatch_errors_with_inconsistent_lengths() {
        // `temperature_2m_max` is shorter than `time` — the invariant
        // guard in fetch() must catch it before iterating.
        let body = json!({
            "daily": {
                "time": ["2026-05-12", "2026-05-13"],
                "temperature_2m_max": [18.5],
                "temperature_2m_min": [9.1, 10.3],
                "precipitation_sum": [0.0, 1.2],
                "weather_code": [1, 80]
            }
        });
        let captured = Arc::new(Mutex::new(None));
        let base = spawn_open_meteo(body, captured.clone()).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let err = client
            .fetch(47.0, 8.0, Horizon::Tomorrow, "Zürich")
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("inconsistent lengths"),
            "expected inconsistent-lengths error; got: {err}"
        );
    }

    /// Verifies the 3-second hard timeout on the HTTP client. Server
    /// sleeps 4 seconds before responding; fetch must error within
    /// ~3.5 seconds (3s reqwest timeout plus a small slack). Marked
    /// `#[ignore]` so it doesn't slow `cargo test` on the laptop —
    /// run manually with `--ignored`.
    #[tokio::test]
    #[ignore = "real-time test: sleeps ~3 seconds to verify the timeout fires"]
    async fn fetch_errors_within_3_5_seconds_when_server_hangs() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/v1/forecast",
            get(|| async {
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                Json(json!({"daily": {
                    "time": ["2026-05-12"],
                    "temperature_2m_max": [18.0],
                    "temperature_2m_min": [9.0],
                    "precipitation_sum": [0.0],
                    "weather_code": [1]
                }}))
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let base = format!("http://{}", addr);

        let client = WeatherClient::with_base_url(base).unwrap();
        let started = std::time::Instant::now();
        let err = client
            .fetch(47.0, 8.0, Horizon::Today, "Zürich")
            .await
            .unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            elapsed <= std::time::Duration::from_millis(3_500),
            "fetch should bail within 3.5s; took {elapsed:?} (err: {err})"
        );
        assert!(
            elapsed >= std::time::Duration::from_millis(2_500),
            "fetch shouldn't bail before the 3s timeout; took {elapsed:?} (err: {err})"
        );
    }
}
