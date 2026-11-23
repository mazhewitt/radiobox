//! Mr. Green private recycling pickup — HTTP client, German date
//! parser, and a `StreamLoader` impl that fetches per-ask (no cache).
//!
//! The household subscribes to Mr. Green Home Plus (biweekly pickup,
//! PLZ 8700). Mr. Green exposes a clean public JSON API per
//! (zip, cadence); we POST a hardcoded body on every dispatch and
//! parse the returned `"30. Mai 2026"` strings via a 12-entry DE
//! month table.
//!
//! The outbound HTTP path uses a plain `reqwest::Client` (NOT the
//! gluetun-routed BBC tier2 client) — Mr. Green is a Swiss service
//! and routing Swiss traffic through a UK PoP would invite the same
//! Akamai anti-scrape rejection the BBC stack hits on standard
//! NordVPN PoPs.

use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde::Deserialize;

use crate::waste_schedule::{LoadError, Stream, StreamLoader};

/// API endpoint. Hardcoded — see design.md "Decision: Hardcoded
/// zip=8700, type=biweekly".
const MR_GREEN_ENDPOINT: &str = "https://api-service.mr-green.ch/api/system/pickup-dates";
/// Household tier: Mr. Green Home Plus = biweekly.
const MR_GREEN_ZIP: &str = "8700";
const MR_GREEN_TYPE: &str = "biweekly";

/// 12-entry German month-name table. Keys are the API's lowercase
/// month strings (the response yields `"30. Mai 2026"` — title-cased
/// — so we lowercase before lookup).
const DE_MONTHS: [(&str, u32); 12] = [
    ("januar", 1),
    ("februar", 2),
    ("märz", 3),
    ("april", 4),
    ("mai", 5),
    ("juni", 6),
    ("juli", 7),
    ("august", 8),
    ("september", 9),
    ("oktober", 10),
    ("november", 11),
    ("dezember", 12),
];

/// Parse a German API date string like `"30. Mai 2026"` →
/// `NaiveDate(2026-05-30)`. Returns `LoadError::BadDateString` for
/// any input the 12-month table can't decode — that's an invariant
/// violation (the API never sends anything else) and surfaces as a
/// loud test failure rather than a user-facing message.
pub fn parse_de_date(s: &str) -> Result<NaiveDate, LoadError> {
    let trimmed = s.trim();
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() != 3 {
        return Err(LoadError::BadDateString(s.to_string()));
    }
    let day_str = parts[0].trim_end_matches('.');
    let day: u32 = day_str
        .parse()
        .map_err(|_| LoadError::BadDateString(s.to_string()))?;
    let month_lower = parts[1].to_lowercase();
    let month = DE_MONTHS
        .iter()
        .find(|(name, _)| *name == month_lower)
        .map(|(_, m)| *m)
        .ok_or_else(|| LoadError::BadDateString(s.to_string()))?;
    let year: i32 = parts[2]
        .parse()
        .map_err(|_| LoadError::BadDateString(s.to_string()))?;
    NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| LoadError::BadDateString(s.to_string()))
}

/// API response envelope. The `data` array contains one entry per
/// matching (zip, town); for a single-zip query that's one entry.
#[derive(Debug, Deserialize)]
struct ApiResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: Vec<TownDates>,
}

#[derive(Debug, Deserialize)]
struct TownDates {
    #[serde(default)]
    date: Vec<String>,
}

/// Abstraction over "go fetch the pickup-date list". Trait is split
/// from the loader so the loader can be unit-tested without the
/// network — see `FakeMrGreenClient` under `#[cfg(test)]`.
#[async_trait]
pub trait MrGreenClient: Send + Sync {
    async fn fetch_pickup_dates(&self) -> Result<Vec<NaiveDate>, LoadError>;
}

/// Real client wrapping `reqwest::Client` with 5 s connect / 10 s
/// total timeouts.
pub struct ReqwestMrGreenClient {
    http: reqwest::Client,
    endpoint: String,
}

impl ReqwestMrGreenClient {
    pub fn new() -> Result<Self, reqwest::Error> {
        Self::with_endpoint(MR_GREEN_ENDPOINT)
    }

    /// Test seam: point the client at a local server instead of the
    /// live API. Production always goes through `new()`.
    pub fn with_endpoint(endpoint: &str) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            http,
            endpoint: endpoint.to_string(),
        })
    }
}

#[async_trait]
impl MrGreenClient for ReqwestMrGreenClient {
    async fn fetch_pickup_dates(&self) -> Result<Vec<NaiveDate>, LoadError> {
        let body = serde_json::json!({ "zip": MR_GREEN_ZIP, "type": MR_GREEN_TYPE });
        let resp = self
            .http
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|_| LoadError::Network)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(LoadError::BadStatus(status.as_u16()));
        }
        let parsed: ApiResponse = resp.json().await.map_err(|_| LoadError::Decode)?;
        decode_response(parsed)
    }
}

/// Decode an `ApiResponse` into `Vec<NaiveDate>`. Split out so the
/// fixture deserialization test can exercise it without a live
/// HTTP call.
pub(crate) fn decode_response(resp: ApiResponse) -> Result<Vec<NaiveDate>, LoadError> {
    if !resp.success {
        return Err(LoadError::Decode);
    }
    let first = resp.data.into_iter().next().ok_or(LoadError::Empty)?;
    if first.date.is_empty() {
        return Err(LoadError::Empty);
    }
    first.date.iter().map(|s| parse_de_date(s)).collect()
}

/// `StreamLoader` impl that delegates to a `MrGreenClient`. The
/// `stream` argument is ignored — this loader only services Mr.
/// Green; the registry guarantees only `Stream::MrGreen` calls land
/// here.
pub struct MrGreenApiLoader<C: MrGreenClient> {
    client: C,
}

impl<C: MrGreenClient> MrGreenApiLoader<C> {
    pub fn new(client: C) -> Self {
        Self { client }
    }
}

/// Block on the async client from the synchronous trait. We run
/// inside a Tokio runtime (the orchestrator boots one), so use
/// `block_in_place` + `Handle::block_on` rather than spinning a new
/// runtime per call. The dispatch layer already pays the latency of
/// an outbound HTTPS call (~200 ms from a Swiss PoP) — the bridge
/// is the right shape here because `StreamLoader::dates` is a
/// synchronous trait by design (most loaders are pure-Rust).
///
/// # Panics
///
/// `tokio::task::block_in_place` requires the **multi-thread** Tokio
/// runtime. Production runs under `#[tokio::main]` (multi-thread by
/// default), so the panic site is never reached there. Integration
/// tests that exercise this code path MUST use
/// `#[tokio::test(flavor = "multi_thread")]` — a bare `#[tokio::test]`
/// (current-thread runtime) will panic with "can call blocking only
/// when running on the multi-threaded runtime". See
/// `tests/waste_collection_mr_green_e2e.rs` for the pattern.
impl<C: MrGreenClient + 'static> StreamLoader for MrGreenApiLoader<C> {
    fn dates(&self, _stream: Stream, today: NaiveDate) -> Result<Vec<NaiveDate>, LoadError> {
        let dates = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(self.client.fetch_pickup_dates())
        })?;
        let upcoming: Vec<NaiveDate> = dates.into_iter().filter(|d| *d >= today).collect();
        if upcoming.is_empty() {
            return Err(LoadError::Empty);
        }
        Ok(upcoming)
    }
}

#[cfg(test)]
pub(crate) mod test_doubles {
    use super::*;
    use std::sync::Mutex;

    /// Configurable test double for `MrGreenClient`. Construct with
    /// `with_dates([...])` for the happy path or `with_error(...)`
    /// for a failure path.
    pub struct FakeMrGreenClient {
        outcome: Mutex<Result<Vec<NaiveDate>, LoadError>>,
    }

    impl FakeMrGreenClient {
        pub fn with_dates(dates: Vec<NaiveDate>) -> Self {
            Self {
                outcome: Mutex::new(Ok(dates)),
            }
        }

        pub fn with_error(err: LoadError) -> Self {
            Self {
                outcome: Mutex::new(Err(err)),
            }
        }
    }

    #[async_trait]
    impl MrGreenClient for FakeMrGreenClient {
        async fn fetch_pickup_dates(&self) -> Result<Vec<NaiveDate>, LoadError> {
            self.outcome.lock().unwrap().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_doubles::FakeMrGreenClient;
    use super::*;

    // spec: waste-collection-schedule/mr-green-de-date-parsing
    #[test]
    fn parse_de_date_all_twelve_months() {
        let cases = [
            ("01. Januar 2026", (2026, 1, 1)),
            ("28. Februar 2026", (2026, 2, 28)),
            ("15. März 2026", (2026, 3, 15)),
            ("01. April 2026", (2026, 4, 1)),
            ("30. Mai 2026", (2026, 5, 30)),
            ("08. Juni 2026", (2026, 6, 8)),
            ("06. Juli 2026", (2026, 7, 6)),
            ("10. August 2026", (2026, 8, 10)),
            ("07. September 2026", (2026, 9, 7)),
            ("12. Oktober 2026", (2026, 10, 12)),
            ("09. November 2026", (2026, 11, 9)),
            ("07. Dezember 2026", (2026, 12, 7)),
        ];
        for (s, (y, m, d)) in cases {
            assert_eq!(
                parse_de_date(s).unwrap(),
                NaiveDate::from_ymd_opt(y, m, d).unwrap(),
                "parse failed for {s}",
            );
        }
    }

    #[test]
    fn parse_de_date_rejects_malformed() {
        for bad in [
            "30. Hokus 2026",
            "Mai 30 2026",
            "30. Mai",
            "",
            "30..Mai 2026",
            "thirty Mai 2026",
        ] {
            let err = parse_de_date(bad).unwrap_err();
            assert!(
                matches!(err, LoadError::BadDateString(_)),
                "expected BadDateString for {bad:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn fixture_decodes_to_expected_date_list() {
        // The fixture was captured live from the API on 2026-05-23
        // (zip=8700, type=biweekly). The exact 15-date list is pinned
        // here so any future drift in API shape or DE date parsing
        // trips a loud test failure rather than a silent regression.
        let raw = include_str!("../../tests/fixtures/mr_green_8700_biweekly.json");
        let parsed: ApiResponse = serde_json::from_str(raw).expect("fixture deserializes");
        let dates = decode_response(parsed).expect("fixture decodes");
        let expected: Vec<NaiveDate> = [
            (2026, 5, 30),
            (2026, 6, 8),
            (2026, 6, 22),
            (2026, 7, 6),
            (2026, 7, 20),
            (2026, 8, 10),
            (2026, 8, 24),
            (2026, 9, 7),
            (2026, 9, 21),
            (2026, 10, 12),
            (2026, 10, 26),
            (2026, 11, 9),
            (2026, 11, 23),
            (2026, 12, 7),
            (2026, 12, 21),
        ]
        .iter()
        .map(|(y, m, d)| NaiveDate::from_ymd_opt(*y, *m, *d).unwrap())
        .collect();
        assert_eq!(dates, expected);
    }

    // spec: waste-collection-schedule/mr-green-next-date-pick
    #[tokio::test(flavor = "multi_thread")]
    async fn loader_returns_filtered_upcoming_dates() {
        let dates = vec![
            NaiveDate::from_ymd_opt(2026, 5, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
            NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
        ];
        let loader = MrGreenApiLoader::new(FakeMrGreenClient::with_dates(dates));
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let got = loader.dates(Stream::MrGreen, today).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], NaiveDate::from_ymd_opt(2026, 5, 30).unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn loader_propagates_network_error() {
        let loader = MrGreenApiLoader::new(FakeMrGreenClient::with_error(LoadError::Network));
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        assert_eq!(
            loader.dates(Stream::MrGreen, today),
            Err(LoadError::Network)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn loader_reports_empty_when_all_dates_are_past() {
        let dates = vec![NaiveDate::from_ymd_opt(2026, 5, 1).unwrap()];
        let loader = MrGreenApiLoader::new(FakeMrGreenClient::with_dates(dates));
        let today = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
        assert_eq!(loader.dates(Stream::MrGreen, today), Err(LoadError::Empty));
    }

    // ── Live API smoke (task 9.2). `cargo test --ignored mr_green_live`
    //    hits the real endpoint from the dev machine.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn mr_green_live_fetches_real_dates() {
        let client = ReqwestMrGreenClient::new().expect("build reqwest client");
        let dates = client.fetch_pickup_dates().await.expect("API responds");
        assert!(!dates.is_empty(), "Mr. Green API returned no dates");
        eprintln!("Mr. Green live dates: {dates:?}");
    }
}
