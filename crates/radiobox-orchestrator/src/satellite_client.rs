//! HTTP client for the satellite (wakeword) container's loopback API.
//!
//! Wraps the satellite's `/chime/start`, `/chime/stop`, `/chime/duck`,
//! `/chime/restore`, and `/play-canned/<id>` endpoints in a single
//! struct that owns a pooled `reqwest::Client` and the base URL. Mounted
//! on `ServerState` as `Arc<SatelliteClient>`, parallel to
//! `WeatherClient`, `BridgeClient`, and `SpotifyClient`.
//!
//! The satellite is on the same host as the orchestrator container per
//! `project_radiobox` memory; we always reach it via loopback.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::Config;

/// Default per-request timeout for non-blocking satellite calls
/// (`stop`, `duck`, `restore`, `play_canned`). The `start_chime`
/// override (70s) lives in [`SatelliteClient::start_chime`] — it must
/// outlast the satellite-side 60s auto-silence (see voice-timers
/// §4.3) so we never time out BEFORE the satellite does.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// Timeout override for `POST /chime/start`. Padded by ~10s above the
/// satellite-side 60s auto-silence timer so the orchestrator always
/// lets the satellite finish (or fail) on its own schedule.
const CHIME_START_TIMEOUT: Duration = Duration::from_secs(70);

#[derive(Debug)]
pub enum SatelliteError {
    /// Connect refused, DNS failure, socket error, or other transport
    /// failure that isn't a timeout.
    Unreachable(String),
    /// Request exceeded its configured timeout.
    Timeout,
    /// Satellite returned HTTP 404 (e.g. unknown `play-canned` id).
    /// Caller-actionable: the canned-confirm path falls back to Piper.
    NotFound { body: String },
    /// Satellite returned HTTP 503 (e.g. canned manifest empty).
    /// Caller-actionable: the canned-confirm path falls back to Piper.
    ServiceUnavailable { body: String },
    /// Satellite returned a non-2xx status not classified above
    /// (5xx, unhandled 4xx, etc).
    Server { status: u16, body: String },
    /// Satellite returned a body the orchestrator could not parse.
    BadResponse(String),
}

impl std::fmt::Display for SatelliteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SatelliteError::Unreachable(m) => write!(f, "satellite unreachable: {m}"),
            SatelliteError::Timeout => write!(f, "satellite request timed out"),
            SatelliteError::NotFound { body } => write!(f, "satellite 404: {body}"),
            SatelliteError::ServiceUnavailable { body } => write!(f, "satellite 503: {body}"),
            SatelliteError::Server { status, body } => {
                write!(f, "satellite returned HTTP {status}: {body}")
            }
            SatelliteError::BadResponse(m) => write!(f, "satellite bad response: {m}"),
        }
    }
}

impl std::error::Error for SatelliteError {}

fn classify_send_error(err: reqwest::Error) -> SatelliteError {
    if err.is_timeout() {
        SatelliteError::Timeout
    } else {
        SatelliteError::Unreachable(err.to_string())
    }
}

fn classify_status(status: reqwest::StatusCode, body: String) -> SatelliteError {
    match status {
        reqwest::StatusCode::NOT_FOUND => SatelliteError::NotFound { body },
        reqwest::StatusCode::SERVICE_UNAVAILABLE => SatelliteError::ServiceUnavailable { body },
        s => SatelliteError::Server {
            status: s.as_u16(),
            body,
        },
    }
}

#[derive(Debug, Clone, Serialize)]
struct ChimeStartBody {
    wav_file: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChimeStartResponse {
    /// True if the chime played to completion; false if the satellite-side
    /// auto-silence timer (60s) elapsed first or the chime was interrupted
    /// by a `/chime/stop` call.
    #[serde(default)]
    pub completed: bool,
    /// True if the playback ended early because someone called `/chime/stop`.
    #[serde(default)]
    pub interrupted: bool,
    /// Milliseconds the WAV played for. Useful for diagnostics.
    #[serde(default)]
    pub played_ms: u64,
}

/// HTTP client for the satellite container.
///
/// Holds a single pooled `reqwest::Client` plus the satellite base URL.
/// The `dry_run` flag short-circuits every method to a success-ish stub,
/// preserving the legacy `cfg.dry_run` behaviour without leaking
/// `Config` into the struct's interface.
pub struct SatelliteClient {
    http: reqwest::Client,
    base_url: String,
    dry_run: bool,
}

impl SatelliteClient {
    /// Production constructor. Reads `satellite_url` and `dry_run` from
    /// `Config`.
    pub fn new(cfg: &Config) -> Result<Self, SatelliteError> {
        let mut client = Self::with_base_url(cfg.satellite_url.clone())?;
        client.dry_run = cfg.dry_run;
        Ok(client)
    }

    /// Test/explicit-URL constructor. Builds a pooled client with the
    /// 5s default timeout and `dry_run: false`. Tests spin an in-process
    /// axum server and hand the resulting `http://127.0.0.1:<port>` URL
    /// to this constructor (mirroring `WeatherClient::with_base_url`).
    pub fn with_base_url(base_url: String) -> Result<Self, SatelliteError> {
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .build()
            .map_err(|e| SatelliteError::Unreachable(e.to_string()))?;
        Ok(Self {
            http,
            base_url,
            dry_run: false,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }

    /// POST `/chime/start` — block until the satellite finishes playing the
    /// chime WAV (or the satellite-side auto-silence elapses). The satellite
    /// is responsible for routing the WAV to `RADIOBOX_CHIME_DEVICE`.
    pub async fn start_chime(&self, wav_file: &str) -> Result<ChimeStartResponse, SatelliteError> {
        if self.dry_run {
            return Ok(ChimeStartResponse {
                completed: true,
                interrupted: false,
                played_ms: 0,
            });
        }
        let resp = self
            .http
            .post(self.url("/chime/start"))
            .timeout(CHIME_START_TIMEOUT)
            .json(&ChimeStartBody {
                wav_file: wav_file.to_string(),
            })
            .send()
            .await
            .map_err(classify_send_error)?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(classify_status(status, body));
        }
        serde_json::from_str(&body).map_err(|e| SatelliteError::BadResponse(e.to_string()))
    }

    /// POST `/chime/stop` — interrupt any in-flight chime playback. Returns
    /// 200 even if no chime was playing.
    pub async fn stop_chime(&self) -> Result<(), SatelliteError> {
        if self.dry_run {
            return Ok(());
        }
        let resp = self
            .http
            .post(self.url("/chime/stop"))
            .send()
            .await
            .map_err(classify_send_error)?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(classify_status(status, body));
        }
        Ok(())
    }

    /// POST `/chime/duck` — attenuate the in-flight chime by `delta_db` dB.
    /// Returns `true` if a chime was active and attenuated, `false` if no
    /// chime was playing.
    pub async fn duck(&self, delta_db: u32) -> Result<bool, SatelliteError> {
        if self.dry_run {
            return Ok(false);
        }
        let resp = self
            .http
            .post(self.url("/chime/duck"))
            .json(&serde_json::json!({ "delta_db": delta_db }))
            .send()
            .await
            .map_err(classify_send_error)?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(classify_status(status, body));
        }
        let parsed: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| SatelliteError::BadResponse(e.to_string()))?;
        Ok(parsed
            .get("ducked")
            .and_then(|v| v.as_bool())
            .unwrap_or(false))
    }

    /// POST `/chime/restore` — restore the in-flight chime to full volume.
    /// Returns `true` if a chime was active and restored, `false` if there
    /// was nothing to restore.
    pub async fn restore(&self) -> Result<bool, SatelliteError> {
        if self.dry_run {
            return Ok(false);
        }
        let resp = self
            .http
            .post(self.url("/chime/restore"))
            .send()
            .await
            .map_err(classify_send_error)?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(classify_status(status, body));
        }
        let parsed: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| SatelliteError::BadResponse(e.to_string()))?;
        Ok(parsed
            .get("restored")
            .and_then(|v| v.as_bool())
            .unwrap_or(false))
    }

    /// POST `/cancel-ack` — suppress the satellite's pending deferred
    /// speech ack on the Piper-fallback path (the answer is going to be
    /// Piper-rendered prose that does NOT route through the satellite).
    ///
    /// The satellite returns 202 unconditionally; we widen acceptance
    /// to ANY 2xx here because this is a best-effort fire-and-forget
    /// call and a future satellite version using 200 should still count
    /// as "ack suppressed" rather than degrading to the cancel-failed
    /// WARN path. (Contrast with `play_canned` below, which intentionally
    /// requires exactly 202 because the satellite's response shape carries
    /// dispatch confirmation in the body.)
    ///
    /// Idempotent on the satellite side: a call with no armed timer is
    /// a no-op. Callers (today: `confirmation.rs`) use this fire-and-
    /// forget and log WARN on `Err`.
    pub async fn cancel_ack(&self) -> Result<(), SatelliteError> {
        if self.dry_run {
            return Ok(());
        }
        let resp = self
            .http
            .post(self.url("/cancel-ack"))
            .send()
            .await
            .map_err(classify_send_error)?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        Err(classify_status(status, body))
    }

    /// POST `/play-canned/<id>` — fire-and-forget request that dispatches a
    /// baked canned WAV on the satellite's canned-ack ALSA sink. 202 →
    /// `Ok(())`, 404 → `Err(NotFound)`, 503 → `Err(ServiceUnavailable)`,
    /// other non-2xx → `Err(Server)`. Callers (today: `confirmation.rs`)
    /// fall back to Piper on `NotFound`/`ServiceUnavailable`.
    pub async fn play_canned(&self, phrase_id: &str) -> Result<(), SatelliteError> {
        if self.dry_run {
            return Ok(());
        }
        // Stamp the originating turn's epoch so the satellite can drop this
        // playback if a newer turn has superseded it (single-response
        // guarantee). `0` (unstamped — CLI/`/say`/old-satellite paths)
        // omits the query param entirely and is never gated.
        let epoch = crate::conversation::current_turn_epoch();
        let path = if epoch > 0 {
            format!("/play-canned/{phrase_id}?epoch={epoch}")
        } else {
            format!("/play-canned/{phrase_id}")
        };
        let resp = self
            .http
            .post(self.url(&path))
            .send()
            .await
            .map_err(classify_send_error)?;
        let status = resp.status();
        if status == reqwest::StatusCode::ACCEPTED {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        Err(classify_status(status, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Path;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{json, Value};

    async fn spawn(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{}", addr)
    }

    #[tokio::test]
    async fn start_chime_happy_path_parses_response() {
        let router = Router::new().route(
            "/chime/start",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["wav_file"].as_str(), Some("timer-fire.wav"));
                Json(json!({
                    "completed": true,
                    "interrupted": false,
                    "played_ms": 1234,
                }))
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        let resp = client.start_chime("timer-fire.wav").await.unwrap();
        assert!(resp.completed);
        assert!(!resp.interrupted);
        assert_eq!(resp.played_ms, 1234);
    }

    #[tokio::test]
    async fn stop_chime_happy_path() {
        let router = Router::new().route(
            "/chime/stop",
            post(|| async { Json(json!({ "stopped": true })) }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        client.stop_chime().await.unwrap();
    }

    #[tokio::test]
    async fn duck_parses_ducked_field() {
        let router = Router::new().route(
            "/chime/duck",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["delta_db"].as_u64(), Some(20));
                Json(json!({ "ducked": true }))
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        assert!(client.duck(20).await.unwrap());
    }

    #[tokio::test]
    async fn restore_parses_restored_field() {
        let router = Router::new().route(
            "/chime/restore",
            post(|| async { Json(json!({ "restored": true })) }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        assert!(client.restore().await.unwrap());
    }

    #[tokio::test]
    async fn play_canned_202_returns_ok() {
        let router = Router::new().route(
            "/play-canned/:id",
            post(|Path(id): Path<String>| async move {
                (StatusCode::ACCEPTED, Json(json!({ "id": id })))
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        client.play_canned("playing_radio_4").await.unwrap();
    }

    #[tokio::test]
    async fn play_canned_stamps_originating_turn_epoch() {
        // Task 2.4: a /play-canned dispatch carries the originating turn's
        // epoch (read from the turn-epoch task-local) as an `epoch=` query
        // param, so the satellite can gate stale playback.
        use std::sync::{Arc, Mutex as StdMutex};
        let captured: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let cap = captured.clone();
        let router = Router::new().route(
            "/play-canned/:id",
            post(move |axum::extract::RawQuery(q): axum::extract::RawQuery| {
                let cap = cap.clone();
                async move {
                    *cap.lock().unwrap() = q;
                    StatusCode::ACCEPTED
                }
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        crate::conversation::with_turn_epoch(async {
            crate::conversation::set_turn_epoch(7);
            client.play_canned("playing_radio_4").await.unwrap();
        })
        .await;
        assert_eq!(captured.lock().unwrap().as_deref(), Some("epoch=7"));
    }

    #[tokio::test]
    async fn play_canned_stamps_turn_local_epoch_structurally() {
        // The turn carries ITS OWN epoch to dispatch. `play_canned` reads
        // only the turn-epoch task-local and holds no `ServerState`, so it
        // structurally cannot read the live (possibly-superseded)
        // `Conversation` epoch — the own-vs-live distinction is enforced by
        // construction here. (The own-vs-live race that DOES matter is the
        // Piper gate, covered by `confirmation::tests::
        // superseded_piper_prose_is_skipped_at_orchestrator`.)
        use std::sync::{Arc, Mutex as StdMutex};
        let captured: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let cap = captured.clone();
        let router = Router::new().route(
            "/play-canned/:id",
            post(move |axum::extract::RawQuery(q): axum::extract::RawQuery| {
                let cap = cap.clone();
                async move {
                    *cap.lock().unwrap() = q;
                    StatusCode::ACCEPTED
                }
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();

        // The dispatch reads ONLY the turn-epoch task-local — `play_canned`
        // is a method on `SatelliteClient`, which holds no `ServerState`,
        // so it structurally cannot read the live (possibly-superseded)
        // `Conversation` epoch. We set the turn-local to 1 (and would-be
        // live epoch could be anything higher); the request must carry the
        // turn's own epoch, 1.
        crate::conversation::with_turn_epoch(async {
            crate::conversation::set_turn_epoch(1);
            client.play_canned("playing_radio_4").await.unwrap();
        })
        .await;

        assert_eq!(
            captured.lock().unwrap().as_deref(),
            Some("epoch=1"),
            "must stamp the turn's own epoch from the task-local",
        );
    }

    #[tokio::test]
    async fn play_canned_unstamped_omits_epoch_query() {
        // Back-compat: outside any turn-epoch scope (CLI/`/say`/old
        // satellite), current_turn_epoch()==0 and no epoch query is sent —
        // the request stays byte-identical to the pre-epoch behaviour.
        use std::sync::{Arc, Mutex as StdMutex};
        let captured: Arc<StdMutex<Option<String>>> =
            Arc::new(StdMutex::new(Some("sentinel".into())));
        let cap = captured.clone();
        let router = Router::new().route(
            "/play-canned/:id",
            post(move |axum::extract::RawQuery(q): axum::extract::RawQuery| {
                let cap = cap.clone();
                async move {
                    *cap.lock().unwrap() = q;
                    StatusCode::ACCEPTED
                }
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        // No with_turn_epoch scope.
        client.play_canned("playing_radio_4").await.unwrap();
        assert_eq!(captured.lock().unwrap().as_deref(), None);
    }

    #[tokio::test]
    async fn play_canned_404_maps_to_not_found() {
        let router = Router::new().route(
            "/play-canned/:id",
            post(|| async {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "unknown_canned_id" })),
                )
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        let err = client.play_canned("nope").await.unwrap_err();
        assert!(matches!(err, SatelliteError::NotFound { .. }), "got {err}");
    }

    #[tokio::test]
    async fn play_canned_503_maps_to_service_unavailable() {
        let router = Router::new().route(
            "/play-canned/:id",
            post(|| async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({ "error": "manifest_empty" })),
                )
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        let err = client.play_canned("anything").await.unwrap_err();
        assert!(
            matches!(err, SatelliteError::ServiceUnavailable { .. }),
            "got {err}"
        );
    }

    #[tokio::test]
    async fn stop_chime_500_maps_to_server() {
        let router = Router::new().route(
            "/chime/stop",
            post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        let err = client.stop_chime().await.unwrap_err();
        assert!(
            matches!(err, SatelliteError::Server { status: 500, .. }),
            "got {err}"
        );
    }

    #[tokio::test]
    async fn unreachable_address_yields_unreachable_error() {
        // 127.0.0.1:1 — nothing's bound there, connect refused.
        let client = SatelliteClient::with_base_url("http://127.0.0.1:1".into()).unwrap();
        let err = client.stop_chime().await.unwrap_err();
        assert!(matches!(err, SatelliteError::Unreachable(_)), "got {err}");
    }

    /// Server accepts the TCP connection but never responds. The client's
    /// 5s default request timeout must fire and surface as
    /// `SatelliteError::Timeout` (not `Unreachable`).
    ///
    /// Marked `#[ignore]` because it sleeps the full 5s — run manually
    /// with `--ignored`. Mirrors the pattern from
    /// `weather_client::tests::fetch_errors_within_3_5_seconds_when_server_hangs`.
    #[tokio::test]
    #[ignore = "real-time test: sleeps ~5s to verify the timeout fires"]
    async fn hanging_server_yields_timeout_error() {
        let router = Router::new().route(
            "/chime/stop",
            post(|| async {
                tokio::time::sleep(Duration::from_secs(10)).await;
                Json(json!({ "stopped": true }))
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        let err = client.stop_chime().await.unwrap_err();
        assert!(matches!(err, SatelliteError::Timeout), "got {err}");
    }

    /// Regression guard: `start_chime` must apply its 70s override on top
    /// of the 5s client default. The stub satellite sleeps 6s (above the
    /// 5s default, below the 70s override); the call must complete cleanly
    /// instead of erroring with `Timeout`.
    ///
    /// Marked `#[ignore]` because it sleeps 6s — run manually with
    /// `--ignored`.
    #[tokio::test]
    #[ignore = "real-time test: sleeps ~6s to verify the 70s start_chime override"]
    async fn start_chime_70s_timeout_override_survives_client_default() {
        let router = Router::new().route(
            "/chime/start",
            post(|_: Json<Value>| async {
                tokio::time::sleep(Duration::from_secs(6)).await;
                Json(json!({
                    "completed": true,
                    "interrupted": false,
                    "played_ms": 6000,
                }))
            }),
        );
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        let resp = client
            .start_chime("timer-fire.wav")
            .await
            .expect("start_chime must wait past the 5s default");
        assert!(resp.completed);
    }

    #[tokio::test]
    async fn dry_run_short_circuits_every_method() {
        let mut client = SatelliteClient::with_base_url("http://127.0.0.1:1".into()).unwrap();
        client.dry_run = true;
        assert!(client.start_chime("x.wav").await.unwrap().completed);
        client.stop_chime().await.unwrap();
        assert!(!client.duck(20).await.unwrap());
        assert!(!client.restore().await.unwrap());
        client.play_canned("anything").await.unwrap();
        client.cancel_ack().await.unwrap();
    }

    // ---- cancel_ack ----
    //
    // Tests 2.1 + 2.2 from
    // openspec/changes/cancel-deferred-ack-on-piper-fallback/tasks.md.

    #[tokio::test]
    async fn cancel_ack_202_returns_ok() {
        // Task 2.1 — happy path: satellite returns 202, client returns Ok.
        let router = Router::new().route("/cancel-ack", post(|| async { StatusCode::ACCEPTED }));
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        client.cancel_ack().await.expect("202 must surface as Ok");
    }

    #[tokio::test]
    async fn cancel_ack_transport_error_returns_err() {
        // Task 2.2 — transport failure must return Err (not panic) so
        // callers can log and proceed with Piper.
        // 127.0.0.1:1 is closed → connect refused.
        let client = SatelliteClient::with_base_url("http://127.0.0.1:1".into()).unwrap();
        let err = client.cancel_ack().await.unwrap_err();
        assert!(
            matches!(err, SatelliteError::Unreachable(_)),
            "expected Unreachable on connect-refused, got {err}",
        );
    }

    #[tokio::test]
    async fn cancel_ack_accepts_any_2xx() {
        // Spec says "treating any 2xx as success" — 200 should also be Ok.
        let router = Router::new().route("/cancel-ack", post(|| async { StatusCode::OK }));
        let base = spawn(router).await;
        let client = SatelliteClient::with_base_url(base).unwrap();
        client.cancel_ack().await.expect("200 must surface as Ok");
    }
}
