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
//! un-suffixed deserialiser. We request exactly one model. ICON-CH2 only
//! covers Switzerland and the Alps: elsewhere open-meteo answers the pinned
//! request with `400 {"reason":"No data is available for this location"}`,
//! and `fetch` asks once more with NO `models=` parameter at all (open-meteo's
//! default best-match model, still un-suffixed). Open-meteo's own 400 is the
//! domain test — there is deliberately no bounding box here. Any other model
//! problem errors out and the orchestrator's fetch-failure path speaks the
//! error template.
//!
//! Retry policy (weather-skill-followups §3): a failed first attempt
//! sleeps 300 ms and retries exactly once with another 3-second timeout.
//! Worst-case wall-clock for the failure path is ~6.3 s. The no-data 400
//! is deterministic, so it skips that retry and goes straight to the
//! unpinned URL, which gets the same retry-once policy. A no-data 400 on
//! the pinned RETRY (first attempt transient) also falls back, so the
//! out-of-domain worst case is ~12.6 s. Coordinates found outside the
//! domain are memoised in-process (2 dp, no TTL — the domain doesn't move)
//! and go straight to the unpinned URL on later fetches.
//!
//! Hourly/current data (weather-skill-followups §4): for `Horizon::Today`
//! and `Horizon::Tomorrow`, the request also asks for `current_weather=true`
//! and an hourly block (`temperature_2m,precipitation,weather_code,
//! apparent_temperature`); `Horizon::ThisWeek` stays daily-only. For
//! `Horizon::Tomorrow` the hourly arrays are sliced to tomorrow's 24
//! entries before returning, using the date string from `daily.time[1]`
//! (open-meteo's view of "tomorrow" in the location's timezone, courtesy
//! of `timezone=auto`).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

pub(crate) const DEFAULT_BASE_URL: &str = "https://api.open-meteo.com";

/// Open-meteo's 400 reason when the pinned model has no grid at the
/// requested coordinates (location outside the ICON-CH2 domain).
const NO_DATA_REASON: &str = "No data is available for this location";

/// The pinned request hit a location outside the model's domain. Kept as
/// a distinct type so `fetch` can tell it apart from transient failures.
#[derive(Debug)]
struct OutsideModelDomain(String);

impl std::fmt::Display for OutsideModelDomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "open-meteo returned 400 Bad Request: {}", self.0)
    }
}

impl std::error::Error for OutsideModelDomain {}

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

    /// Whether this horizon needs the intraday data block (hourly arrays
    /// plus `current_weather`). Today and Tomorrow want it for the
    /// "story" prose prompts; ThisWeek does not.
    fn wants_intraday(self) -> bool {
        matches!(self, Horizon::Today | Horizon::Tomorrow)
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

/// open-meteo's `current_weather` block — present only for Today/Tomorrow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CurrentWeather {
    /// ISO timestamp in the location's timezone (e.g. "2026-05-23T15:00").
    pub time: String,
    pub temperature: f64,
    pub weathercode: u32,
}

/// open-meteo's `hourly` block — present only for Today/Tomorrow. For
/// Tomorrow the arrays are pre-sliced to the 24 hours of tomorrow in the
/// location's timezone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HourlyForecast {
    /// ISO timestamps in the location's timezone (e.g. "2026-05-23T15:00").
    pub time: Vec<String>,
    pub temperature_2m: Vec<f64>,
    pub precipitation: Vec<f64>,
    pub weather_code: Vec<u32>,
    pub apparent_temperature: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Forecast {
    pub horizon: &'static str,
    pub location_name: String,
    pub days: Vec<DayForecast>,
    /// Set for `Horizon::Today` / `Horizon::Tomorrow`. `None` for
    /// `Horizon::ThisWeek` and for any horizon when the response omits
    /// the block.
    pub current: Option<CurrentWeather>,
    /// Set for `Horizon::Today` / `Horizon::Tomorrow`. For Tomorrow the
    /// arrays are sliced to tomorrow's local date before returning. For
    /// `Horizon::ThisWeek` this is `None`.
    pub hourly: Option<HourlyForecast>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoResponse {
    daily: OpenMeteoDaily,
    #[serde(default)]
    current_weather: Option<CurrentWeather>,
    #[serde(default)]
    hourly: Option<OpenMeteoHourly>,
}

/// Daily arrays as open-meteo sends them. Values are `Option` because a
/// pinned model (`meteoswiss_icon_ch2`, ~120 h horizon) pads days past its
/// horizon with `null` rather than shortening the arrays; `fetch` drops any
/// day with a missing value instead of failing the whole forecast.
#[derive(Debug, Deserialize)]
struct OpenMeteoDaily {
    time: Vec<String>,
    temperature_2m_max: Vec<Option<f64>>,
    temperature_2m_min: Vec<Option<f64>>,
    precipitation_sum: Vec<Option<f64>>,
    weather_code: Vec<Option<u32>>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoHourly {
    time: Vec<String>,
    temperature_2m: Vec<f64>,
    precipitation: Vec<f64>,
    weather_code: Vec<u32>,
    apparent_temperature: Vec<f64>,
}

pub struct WeatherClient {
    http: reqwest::Client,
    base_url: String,
    /// Coordinates (lat/lon × 100, rounded) known to be outside the
    /// ICON-CH2 domain; these skip the pinned request.
    outside_domain: Mutex<HashSet<(i64, i64)>>,
}

fn coord_key(lat: f64, lon: f64) -> (i64, i64) {
    ((lat * 100.0).round() as i64, (lon * 100.0).round() as i64)
}

impl WeatherClient {
    /// New client with a 3-second hard timeout per attempt. The
    /// orchestrator can't afford to block longer per attempt — see latency
    /// budget in the plan: the user is waiting for a spoken reply. A
    /// single retry with 300 ms backoff is layered on top inside `fetch`.
    ///
    /// The base URL comes from `Config.subsystems.open_meteo_base_url`
    /// (env `OPEN_METEO_BASE_URL`, default open-meteo's public API), which
    /// is also how integration tests point it at a mock.
    pub fn with_base_url(base_url: String) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .context("building weather http client")?;
        Ok(Self {
            http,
            base_url,
            outside_domain: Mutex::new(HashSet::new()),
        })
    }

    /// `pin_model` adds `models=meteoswiss_icon_ch2`; without it open-meteo
    /// picks its default model (the outside-domain fallback).
    fn build_url(&self, lat: f64, lon: f64, horizon: Horizon, pin_model: bool) -> String {
        let base = self.base_url.trim_end_matches('/');
        let days = horizon.forecast_days();
        // `timezone=auto` is REQUIRED so open-meteo returns timestamps and
        // day boundaries in the location's local time — the orchestrator
        // relies on this when slicing the hourly array for Tomorrow.
        let models = if pin_model {
            "&models=meteoswiss_icon_ch2"
        } else {
            ""
        };
        let mut url = format!(
            "{base}/v1/forecast?latitude={lat}&longitude={lon}{models}\
             &daily=temperature_2m_max,temperature_2m_min,precipitation_sum,weather_code\
             &forecast_days={days}&timezone=auto"
        );
        if horizon.wants_intraday() {
            url.push_str("&current_weather=true");
            url.push_str("&hourly=temperature_2m,precipitation,weather_code,apparent_temperature");
        }
        url
    }

    /// Single HTTP attempt. Maps reqwest errors and non-2xx into
    /// `anyhow::Error` so the retry loop can treat them uniformly.
    async fn fetch_once(&self, url: &str) -> Result<String> {
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::BAD_REQUEST && is_no_data_reason(&body) {
                return Err(OutsideModelDomain(body).into());
            }
            anyhow::bail!("open-meteo returned {status}: {body}");
        }
        resp.text().await.with_context(|| "reading open-meteo body")
    }

    /// `fetch_once` plus the retry-once policy. An `OutsideModelDomain`
    /// answer is deterministic, so it is returned without retrying.
    async fn fetch_with_retry(&self, url: &str) -> Result<String> {
        // First failure is silent — only the final outcome is
        // interesting. Backoff is fixed 300 ms; exponential adds
        // complexity for no real benefit at one retry.
        match self.fetch_once(url).await {
            Ok(b) => Ok(b),
            Err(e) if e.is::<OutsideModelDomain>() => Err(e),
            Err(_first_err) => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                self.fetch_once(url).await
            }
        }
    }

    pub async fn fetch(
        &self,
        lat: f64,
        lon: f64,
        horizon: Horizon,
        location_name: &str,
    ) -> Result<Forecast> {
        let key = coord_key(lat, lon);
        let known_outside = self.outside_domain.lock().unwrap().contains(&key);
        let url = self.build_url(lat, lon, horizon, !known_outside);
        debug!(url = %url, horizon = horizon.as_str(), "weather: fetch");

        let body = match self.fetch_with_retry(&url).await {
            Ok(b) => b,
            Err(e) if !known_outside && e.is::<OutsideModelDomain>() => {
                self.outside_domain.lock().unwrap().insert(key);
                let url = self.build_url(lat, lon, horizon, false);
                info!(location = %location_name, horizon = horizon.as_str(),
                      "weather: location outside ICON-CH2 domain; using open-meteo default model");
                self.fetch_with_retry(&url)
                    .await
                    .context("open-meteo default-model fallback")?
            }
            Err(e) => return Err(e),
        };

        let parsed: OpenMeteoResponse =
            serde_json::from_str(&body).with_context(|| "decoding open-meteo response")?;

        let daily = parsed.daily;
        let n = daily.time.len();
        if daily.temperature_2m_max.len() != n
            || daily.temperature_2m_min.len() != n
            || daily.precipitation_sum.len() != n
            || daily.weather_code.len() != n
        {
            anyhow::bail!("open-meteo daily arrays have inconsistent lengths");
        }

        // A day with any null value is beyond the pinned model's horizon
        // (or otherwise unusable): skip it rather than fail the fetch.
        let mut days: Vec<DayForecast> = (0..n)
            .filter_map(|i| {
                Some(DayForecast {
                    date: daily.time[i].clone(),
                    temp_max_c: daily.temperature_2m_max[i]?,
                    temp_min_c: daily.temperature_2m_min[i]?,
                    precipitation_mm: daily.precipitation_sum[i]?,
                    weather_code: daily.weather_code[i]?,
                })
            })
            .collect();

        // For Tomorrow we asked for two days (today + tomorrow). Identify
        // tomorrow's local date from the daily array BEFORE truncating
        // `days`, so the hourly slice below picks the right entries.
        let tomorrow_date: Option<String> = matches!(horizon, Horizon::Tomorrow)
            .then(|| daily.time.get(1).cloned())
            .flatten();

        // For "tomorrow", drop today so days[0] is the requested day —
        // unless a null-dropped today already left tomorrow at index 0.
        if matches!(horizon, Horizon::Tomorrow)
            && days.len() >= 2
            && days.first().map(|d| d.date.as_str()) != tomorrow_date.as_deref()
        {
            days.remove(0);
        }
        let want = match horizon {
            Horizon::Today => 1,
            Horizon::Tomorrow => 1,
            Horizon::ThisWeek => 5,
        };
        days.truncate(want);
        if days.is_empty() {
            anyhow::bail!("open-meteo returned no daily entries");
        }

        // ThisWeek must NOT carry hourly/current_weather. The request
        // doesn't ask for them, so a well-behaved open-meteo returns
        // `None`; assert that contract here.
        if matches!(horizon, Horizon::ThisWeek) {
            if parsed.current_weather.is_some() {
                anyhow::bail!(
                    "open-meteo unexpectedly returned current_weather on a ThisWeek request"
                );
            }
            if parsed.hourly.is_some() {
                anyhow::bail!("open-meteo unexpectedly returned hourly on a ThisWeek request");
            }
        }

        // Normalise hourly: for Tomorrow, retain only entries whose ISO
        // time string starts with tomorrow's local date. For Today we
        // pass through the full 24-hour array; dispatch_weather slices it
        // to "from-now" at prose-composition time.
        let hourly = parsed.hourly.map(|h| {
            if let Some(date) = tomorrow_date.as_deref() {
                slice_hourly_by_date(h, date)
            } else {
                HourlyForecast {
                    time: h.time,
                    temperature_2m: h.temperature_2m,
                    precipitation: h.precipitation,
                    weather_code: h.weather_code,
                    apparent_temperature: h.apparent_temperature,
                }
            }
        });

        Ok(Forecast {
            horizon: horizon.as_str(),
            location_name: location_name.to_string(),
            days,
            current: parsed.current_weather,
            hourly,
        })
    }
}

// ---------------------------------------------------------------------------
// Geocoder
// ---------------------------------------------------------------------------

/// A successfully resolved location.
#[derive(Clone, Debug, PartialEq)]
pub struct GeocodeHit {
    pub lat: f64,
    pub lon: f64,
    pub canonical_name: String,
}

#[derive(thiserror::Error, Debug)]
pub enum GeocodeError {
    #[error("geocoder HTTP error: {0:#}")]
    Http(#[from] anyhow::Error),
}

pub(crate) const DEFAULT_GEOCODING_BASE_URL: &str = "https://geocoding-api.open-meteo.com";

/// Thin wrapper around the open-meteo geocoding endpoint.
///
/// Owns a separate `reqwest::Client` (1 s timeout) and an in-memory
/// `HashMap` cache (keyed on lowercased-trimmed name). Negative results
/// (`None`) are cached so repeated failed lookups don't hit the network.
pub struct Geocoder {
    http: reqwest::Client,
    base_url: String,
    /// ISO-3166-1 alpha-2 codes, uppercase. First result whose country
    /// code appears here wins; if none match, `results[0]` is used.
    bias: Vec<String>,
    cache: Mutex<HashMap<String, Option<GeocodeHit>>>,
}

#[derive(Debug, Deserialize)]
struct GeocodingResponse {
    #[serde(default)]
    results: Vec<GeocodingResult>,
}

#[derive(Debug, Deserialize)]
struct GeocodingResult {
    name: String,
    latitude: f64,
    longitude: f64,
    country_code: String,
}

impl Geocoder {
    /// Construct with an explicit base URL — in production
    /// `Config.subsystems.open_meteo_geocoding_base_url` (env
    /// `OPEN_METEO_GEOCODING_BASE_URL`, default the public endpoint).
    pub fn with_base_url(base_url: String, bias: Vec<String>) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(1))
            .build()
            .context("building geocoder http client")?;
        Ok(Self {
            http,
            base_url,
            bias,
            cache: Mutex::new(HashMap::new()),
        })
    }

    /// Pre-seed the cache. Call at startup with the household default
    /// location so the default-location path never hits the network.
    pub fn prime(&self, name: &str, lat: f64, lon: f64, canonical: impl Into<String>) {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return;
        }
        self.cache.lock().unwrap().insert(
            key,
            Some(GeocodeHit {
                lat,
                lon,
                canonical_name: canonical.into(),
            }),
        );
    }

    /// Single HTTP attempt to the geocoding endpoint. Returns the raw
    /// response body or an error.
    async fn resolve_once(&self, url: &str) -> anyhow::Result<String> {
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("geocoding-api returned {status}: {body}");
        }
        resp.text().await.with_context(|| "reading geocoding body")
    }

    /// Resolve a place name to lat/lon.
    ///
    /// 1. Empty name → `Ok(None)`.
    /// 2. Cache hit (positive or negative) → return cached value.
    /// 3. HTTP GET with one 300 ms retry on first failure.
    /// 4. Select best result using bias list.
    /// 5. Cache and return.
    pub async fn resolve(&self, name: &str) -> Result<Option<GeocodeHit>, GeocodeError> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(None);
        }

        // Cache lookup — clone out of the lock so the guard doesn't escape.
        {
            let cache = self.cache.lock().unwrap();
            if let Some(cached) = cache.get(&key) {
                return Ok(cached.clone());
            }
        }

        // Build URL using reqwest's Url helper for proper percent-encoding.
        let base = self.base_url.trim_end_matches('/');
        let url = {
            let mut u = reqwest::Url::parse(&format!("{base}/v1/search"))
                .with_context(|| format!("parsing geocoder base URL: {base}"))?;
            u.query_pairs_mut()
                .append_pair("name", name.trim())
                .append_pair("count", "5")
                .append_pair("language", "en");
            u.to_string()
        };
        debug!(url = %url, "geocoder: resolve");

        let body = match self.resolve_once(&url).await {
            Ok(b) => b,
            Err(_first_err) => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                self.resolve_once(&url)
                    .await
                    .with_context(|| format!("geocoding '{name}'"))?
            }
        };

        let parsed: GeocodingResponse =
            serde_json::from_str(&body).with_context(|| "decoding geocoding response")?;

        if parsed.results.is_empty() {
            self.cache.lock().unwrap().insert(key, None);
            return Ok(None);
        }

        // Select: first in-bias result wins; fall back to results[0].
        let pick = parsed
            .results
            .iter()
            .find(|r| self.bias.contains(&r.country_code.to_uppercase()))
            .unwrap_or(&parsed.results[0]);

        let hit = GeocodeHit {
            lat: pick.latitude,
            lon: pick.longitude,
            canonical_name: pick.name.clone(),
        };
        self.cache.lock().unwrap().insert(key, Some(hit.clone()));
        Ok(Some(hit))
    }
}

// ---------------------------------------------------------------------------

/// Whether an open-meteo 400 body carries the no-data-for-location reason.
fn is_no_data_reason(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("reason")?
                .as_str()
                .map(|r| r.contains(NO_DATA_REASON))
        })
        .unwrap_or(false)
}

/// Retain only the hourly entries whose `time` ISO string starts with
/// `date` (formatted `YYYY-MM-DD`). open-meteo's hourly timestamps look
/// like `"2026-05-23T15:00"` in the location's timezone (thanks to
/// `timezone=auto`), so a prefix match is exact.
fn slice_hourly_by_date(h: OpenMeteoHourly, date: &str) -> HourlyForecast {
    let keep: Vec<usize> = h
        .time
        .iter()
        .enumerate()
        .filter_map(|(i, t)| t.starts_with(date).then_some(i))
        .collect();
    let pick_f = |src: &[f64]| keep.iter().map(|&i| src[i]).collect::<Vec<_>>();
    let pick_u = |src: &[u32]| keep.iter().map(|&i| src[i]).collect::<Vec<_>>();
    HourlyForecast {
        time: keep.iter().map(|&i| h.time[i].clone()).collect(),
        temperature_2m: pick_f(&h.temperature_2m),
        precipitation: pick_f(&h.precipitation),
        weather_code: pick_u(&h.weather_code),
        apparent_temperature: pick_f(&h.apparent_temperature),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Json, Router};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    async fn spawn_open_meteo(body: Value, captured: Arc<Mutex<Option<String>>>) -> String {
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

    /// Open-meteo response for a 1-day Today request, with hourly +
    /// current_weather. Hourly has 24 entries dated 2026-05-12.
    pub(super) fn canned_today_with_hourly() -> Value {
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

    /// Open-meteo response for a 2-day Tomorrow request, with hourly +
    /// current_weather. Hourly has 48 entries (24 today + 24 tomorrow).
    fn canned_tomorrow_with_hourly() -> Value {
        let mut hours: Vec<String> = (0..24).map(|h| format!("2026-05-12T{:02}:00", h)).collect();
        hours.extend((0..24).map(|h| format!("2026-05-13T{:02}:00", h)));
        json!({
            "daily": {
                "time": ["2026-05-12", "2026-05-13"],
                "temperature_2m_max": [18.5, 19.2],
                "temperature_2m_min": [9.1, 10.3],
                "precipitation_sum": [0.0, 1.2],
                "weather_code": [1, 80]
            },
            "current_weather": {
                "time": "2026-05-12T15:00",
                "temperature": 16.4,
                "weathercode": 2
            },
            "hourly": {
                "time": hours,
                "temperature_2m": vec![12.0; 48],
                "precipitation": vec![0.0; 48],
                "weather_code": vec![1u32; 48],
                "apparent_temperature": vec![11.5; 48]
            }
        })
    }

    #[tokio::test]
    async fn today_returns_one_day_and_requests_one_forecast_day() {
        let captured = Arc::new(Mutex::new(None));
        let base = spawn_open_meteo(canned_today_with_hourly(), captured.clone()).await;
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
        assert!(f.current.is_some(), "Today must carry current_weather");
        let hourly = f.hourly.expect("Today must carry hourly");
        assert_eq!(hourly.time.len(), 24);

        let qs = captured.lock().unwrap().clone().expect("query string");
        assert!(qs.contains("forecast_days=1"), "got: {qs}");
        assert!(qs.contains("models=meteoswiss_icon_ch2"), "got: {qs}");
        assert!(qs.contains("latitude=47.3769"), "got: {qs}");
        assert!(qs.contains("longitude=8.5417"), "got: {qs}");
        assert!(qs.contains("timezone=auto"), "got: {qs}");
        assert!(qs.contains("current_weather=true"), "got: {qs}");
        assert!(
            qs.contains("hourly=temperature_2m"),
            "Today must request hourly; got: {qs}"
        );
    }

    #[tokio::test]
    async fn tomorrow_drops_today_and_slices_hourly_to_tomorrow() {
        let captured = Arc::new(Mutex::new(None));
        let base = spawn_open_meteo(canned_tomorrow_with_hourly(), captured.clone()).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let f = client
            .fetch(47.0, 8.0, Horizon::Tomorrow, "Zürich")
            .await
            .unwrap();
        assert_eq!(f.horizon, "tomorrow");
        assert_eq!(f.days.len(), 1);
        assert_eq!(f.days[0].date, "2026-05-13");
        assert_eq!(f.days[0].weather_code, 80);
        assert!(f.current.is_some(), "Tomorrow carries current_weather");
        let hourly = f.hourly.expect("Tomorrow carries hourly");
        assert_eq!(
            hourly.time.len(),
            24,
            "tomorrow's hourly slice must have exactly 24 entries"
        );
        assert!(
            hourly.time.iter().all(|t| t.starts_with("2026-05-13")),
            "every hourly entry must be dated tomorrow; got: {:?}",
            hourly.time
        );

        let qs = captured.lock().unwrap().clone().expect("query string");
        assert!(qs.contains("forecast_days=2"), "got: {qs}");
        assert!(qs.contains("timezone=auto"), "got: {qs}");
        assert!(qs.contains("current_weather=true"), "got: {qs}");
        assert!(qs.contains("hourly=temperature_2m"), "got: {qs}");
    }

    // spec: weather-forecast/thisweek-horizon-requests-five-days-with-no-hourly
    #[tokio::test]
    async fn this_week_returns_five_days_and_no_hourly() {
        let captured = Arc::new(Mutex::new(None));
        let base = spawn_open_meteo(canned_5day(), captured.clone()).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let f = client
            .fetch(47.0, 8.0, Horizon::ThisWeek, "Zürich")
            .await
            .unwrap();
        assert_eq!(f.horizon, "this_week");
        assert_eq!(f.days.len(), 5);
        assert!(f.current.is_none(), "ThisWeek must NOT carry current");
        assert!(f.hourly.is_none(), "ThisWeek must NOT carry hourly");

        let qs = captured.lock().unwrap().clone().expect("query string");
        assert!(qs.contains("forecast_days=5"), "got: {qs}");
        assert!(qs.contains("timezone=auto"), "got: {qs}");
        assert!(
            !qs.contains("current_weather="),
            "ThisWeek must NOT request current_weather; got: {qs}"
        );
        assert!(
            !qs.contains("hourly="),
            "ThisWeek must NOT request hourly; got: {qs}"
        );
    }

    /// `models=meteoswiss_icon_ch2` only runs ~120 h ahead, so a 5-day
    /// request made late in a model run's life comes back with the fifth
    /// day null in every field (prod Flims "this week", 2026-09-17:
    /// "decoding open-meteo response: invalid type: null, expected f64").
    /// Incomplete trailing days are dropped, not fatal.
    #[tokio::test]
    async fn this_week_drops_days_the_model_horizon_left_null() {
        let mut body = canned_5day();
        body["daily"]["temperature_2m_max"][4] = Value::Null;
        body["daily"]["temperature_2m_min"][4] = Value::Null;
        body["daily"]["precipitation_sum"][4] = Value::Null;
        body["daily"]["weather_code"][4] = Value::Null;
        let base = spawn_open_meteo(body, Arc::new(Mutex::new(None))).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let f = client
            .fetch(46.83705, 9.28468, Horizon::ThisWeek, "Flims")
            .await
            .expect("a null trailing day must not fail the whole forecast");
        assert_eq!(f.days.len(), 4);
        assert_eq!(f.days[3].date, "2026-05-15");
        assert_eq!(f.days[3].temp_max_c, 14.4);
    }

    /// A null in the MIDDLE of the horizon is not a horizon cutoff — that
    /// day is skipped but the later complete days are still served.
    #[tokio::test]
    async fn a_partially_null_day_is_skipped_not_fatal() {
        let mut body = canned_5day();
        body["daily"]["precipitation_sum"][2] = Value::Null;
        let base = spawn_open_meteo(body, Arc::new(Mutex::new(None))).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let f = client
            .fetch(47.0, 8.0, Horizon::ThisWeek, "Zürich")
            .await
            .unwrap();
        let dates: Vec<&str> = f.days.iter().map(|d| d.date.as_str()).collect();
        assert_eq!(
            dates,
            vec!["2026-05-12", "2026-05-13", "2026-05-15", "2026-05-16"]
        );
    }

    /// Every day null (model has nothing for this location) is still an
    /// error — the skill's spoken fallback needs a failure, not an empty
    /// forecast.
    #[tokio::test]
    async fn all_days_null_is_an_error() {
        let mut body = canned_5day();
        for k in [
            "temperature_2m_max",
            "temperature_2m_min",
            "precipitation_sum",
            "weather_code",
        ] {
            body["daily"][k] = json!([null, null, null, null, null]);
        }
        let base = spawn_open_meteo(body, Arc::new(Mutex::new(None))).await;
        let client = WeatherClient::with_base_url(base).unwrap();

        let err = client
            .fetch(47.0, 8.0, Horizon::ThisWeek, "Zürich")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("no daily entries"), "got: {err:#}");
    }

    #[tokio::test]
    async fn http_error_bubbles_up_after_retry() {
        // Server returns 500 on every attempt; retry exhausts.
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

    use axum::response::IntoResponse;

    // -----------------------------------------------------------------------
    // Geocoder tests (group 3.4 – 3.11)
    // -----------------------------------------------------------------------

    /// Spawn a mock geocoding server that always returns the same JSON body.
    /// Returns the base URL and the captured query string from the last request.
    async fn spawn_geocoder(body: Value, captured: Arc<Mutex<Option<String>>>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = Arc::new(body);
        let router = Router::new().route(
            "/v1/search",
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

    /// Build a typical geocoding response.
    fn geocode_response(hits: Vec<(&str, &str, f64, f64)>) -> Value {
        let arr: Vec<_> = hits
            .into_iter()
            .map(|(name, cc, lat, lon)| {
                json!({
                    "name": name,
                    "country_code": cc,
                    "latitude": lat,
                    "longitude": lon,
                })
            })
            .collect();
        json!({ "results": arr })
    }

    /// 3.4 — Cache hit returns the seeded value without any HTTP request.
    /// Port 9 is a reserved/closed port on most systems; any HTTP attempt
    /// would fail immediately, which would surface as an error.
    // spec: weather-forecast/cached-location-skips-the-network-call
    #[tokio::test]
    async fn geocoder_cache_hit_returns_seeded_value_without_http() {
        let g =
            Geocoder::with_base_url("http://127.0.0.1:9".to_string(), vec!["CH".into()]).unwrap();
        g.prime("Lugano", 46.0037, 8.9511, "Lugano");

        let hit = g.resolve("lugano").await.unwrap().unwrap();
        assert_eq!(hit.canonical_name, "Lugano");
        assert!((hit.lat - 46.0037).abs() < 1e-9);
        assert!((hit.lon - 8.9511).abs() < 1e-9);
    }

    /// 3.5 — Bias picks the in-bias result over a higher-ranked global one.
    // spec: weather-forecast/bias-hit-wins-over-a-higher-ranked-global-result
    #[tokio::test]
    async fn geocoder_bias_picks_in_bias_over_global_rank() {
        let captured = Arc::new(Mutex::new(None));
        let body = geocode_response(vec![
            ("Flimston", "GB", 51.6, -4.9),
            ("Flims", "CH", 46.83, 9.28),
        ]);
        let base = spawn_geocoder(body, captured.clone()).await;
        let g = Geocoder::with_base_url(
            base,
            vec![
                "CH".into(),
                "DE".into(),
                "IT".into(),
                "FR".into(),
                "AT".into(),
            ],
        )
        .unwrap();

        let hit = g.resolve("Flims").await.unwrap().unwrap();
        assert_eq!(hit.canonical_name, "Flims");
        assert!((hit.lat - 46.83).abs() < 1e-6);
        assert!((hit.lon - 9.28).abs() < 1e-6);
    }

    /// 3.6 — When no result matches the bias, falls back to results[0].
    // spec: weather-forecast/global-fallback-for-new-york
    #[tokio::test]
    async fn geocoder_global_fallback_picks_results_0_when_no_bias_match() {
        let captured = Arc::new(Mutex::new(None));
        let body = geocode_response(vec![
            ("London", "GB", 51.5074, -0.1278),
            ("London", "US", 37.1289, -84.0833),
        ]);
        let base = spawn_geocoder(body, captured.clone()).await;
        let g = Geocoder::with_base_url(base, vec!["CH".into()]).unwrap();

        let hit = g.resolve("London").await.unwrap().unwrap();
        assert_eq!(hit.canonical_name, "London");
        assert!(
            (hit.lat - 51.5074).abs() < 1e-6,
            "should be GB London, got lat={}",
            hit.lat
        );
    }

    /// 3.7 — Empty results returns Ok(None) and is negative-cached (second
    /// call doesn't issue another HTTP request).
    #[tokio::test]
    async fn geocoder_empty_results_returns_none_and_negative_caches() {
        let request_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let rc = request_count.clone();
        let router = Router::new().route(
            "/v1/search",
            get(move || {
                let rc = rc.clone();
                async move {
                    rc.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "results": [] }))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let base = format!("http://{}", addr);
        let g = Geocoder::with_base_url(base, vec!["CH".into()]).unwrap();

        let first = g.resolve("xyzzy").await.unwrap();
        assert!(first.is_none(), "expected None for unknown place");

        let second = g.resolve("xyzzy").await.unwrap();
        assert!(second.is_none());
        assert_eq!(
            request_count.load(Ordering::SeqCst),
            1,
            "second call must be served from cache, not HTTP"
        );
    }

    /// 3.8 — First attempt 503, second attempt 200 → Ok(GeocodeHit).
    // spec: weather-forecast/geocoder-first-attempt-transient-failure-is-masked-by-the-retry
    #[tokio::test]
    async fn geocoder_first_503_then_200_succeeds() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_router = attempts.clone();
        let router = Router::new().route(
            "/v1/search",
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
                        geocode_response(vec![("Lugano", "CH", 46.0037, 8.9511)]).to_string(),
                    )
                        .into_response()
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let base = format!("http://{}", addr);
        let g = Geocoder::with_base_url(base, vec!["CH".into()]).unwrap();

        let hit = g
            .resolve("Lugano")
            .await
            .expect("retry should rescue transient")
            .unwrap();
        assert_eq!(hit.canonical_name, "Lugano");
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            2,
            "must make exactly two attempts on a single transient"
        );
    }

    /// 3.9 — Two consecutive 503s return Err(GeocodeError::Http(_)).
    #[tokio::test]
    async fn geocoder_two_consecutive_503s_return_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_router = attempts.clone();
        let router = Router::new().route(
            "/v1/search",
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
        let g = Geocoder::with_base_url(base, vec!["CH".into()]).unwrap();

        let err = g.resolve("Lugano").await.unwrap_err();
        assert!(
            matches!(err, GeocodeError::Http(_)),
            "expected GeocodeError::Http, got: {err:?}"
        );
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            2,
            "must attempt exactly twice"
        );
    }

    /// 3.10 — Cache key is case-insensitive; "Lugano", "LUGANO", "  Lugano  "
    /// all hit the same entry, and no HTTP request is ever issued.
    // spec: weather-forecast/cached-location-skips-the-network-call
    #[tokio::test]
    async fn geocoder_cache_key_is_case_insensitive() {
        let g =
            Geocoder::with_base_url("http://127.0.0.1:9".to_string(), vec!["CH".into()]).unwrap();
        g.prime("Lugano", 46.0037, 8.9511, "Lugano");

        for variant in &["Lugano", "LUGANO", "  Lugano  "] {
            let hit = g
                .resolve(variant)
                .await
                .unwrap_or_else(|e| panic!("resolve({variant:?}) failed: {e:?}"))
                .unwrap_or_else(|| panic!("resolve({variant:?}) returned None"));
            assert_eq!(
                hit.canonical_name, "Lugano",
                "variant {variant:?} returned wrong canonical"
            );
        }
    }

    /// 3.11 — Empty bias list always picks results[0].
    // spec: weather-forecast/bias-list-explicitly-set-to-empty-disables-country-bias
    // spec: weather-forecast/empty-bias-list-disables-preference
    #[tokio::test]
    async fn geocoder_empty_bias_always_picks_results_0() {
        let captured = Arc::new(Mutex::new(None));
        let body = geocode_response(vec![
            ("Springfield", "US", 37.2153, -93.2982),
            ("Springfield", "CH", 47.0, 8.0),
        ]);
        let base = spawn_geocoder(body, captured.clone()).await;
        let g = Geocoder::with_base_url(base, vec![]).unwrap();

        let hit = g.resolve("Springfield").await.unwrap().unwrap();
        assert_eq!(hit.canonical_name, "Springfield");
        assert!(
            (hit.lat - 37.2153).abs() < 1e-6,
            "should be results[0] (US), got lat={}",
            hit.lat
        );
    }

    /// Verifies the 3-second hard timeout on the HTTP client. Server
    /// sleeps so both attempts time out. With the retry layer, the worst
    /// case is roughly 3s + 0.3s + 3s = 6.3s; allow a small slack on top.
    /// Marked `#[ignore]` so it doesn't slow `cargo test`.
    #[tokio::test]
    #[ignore = "real-time test: sleeps ~6+ seconds to verify timeout + retry"]
    async fn fetch_errors_within_retry_budget_when_server_hangs() {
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
            elapsed <= std::time::Duration::from_millis(6_800),
            "fetch should bail within ~6.8s including retry; took {elapsed:?} (err: {err})"
        );
        assert!(
            elapsed >= std::time::Duration::from_millis(5_500),
            "fetch shouldn't bail before two 3s timeouts plus backoff; took {elapsed:?} (err: {err})"
        );
    }
}

#[cfg(test)]
#[path = "weather_client_retry_tests.rs"]
mod retry_tests;
