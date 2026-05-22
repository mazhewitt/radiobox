## 1. Introduce `SatelliteClient` struct (mac-studio / orchestrator crate)

- [x] 1.1 In `crates/radiobox-orchestrator/src/satellite_client.rs`, add a `SatelliteClient { http: reqwest::Client, base_url: String, dry_run: bool }` struct alongside the existing free functions (don't delete the free functions yet — keep tests compiling).
- [x] 1.2 Add `SatelliteClient::with_base_url(base_url: String) -> Result<Self, SatelliteError>` that builds a pooled `reqwest::Client` with a 5s default timeout and `dry_run: false`.
- [x] 1.3 Add `SatelliteClient::new(cfg: &crate::config::Config) -> Result<Self, SatelliteError>` that delegates to `with_base_url(cfg.satellite_url.clone())` then sets `dry_run` from `cfg.dry_run`.

## 2. Refine `SatelliteError` variants (mac-studio)

- [x] 2.1 Extend `SatelliteError` with `Timeout`, `NotFound { body: String }`, `ServiceUnavailable { body: String }` variants; rename `HttpError { status, body }` to `Server { status, body }` (only used for 5xx and other unhandled non-2xx).
- [x] 2.2 Update `impl Display` and any `match` arms in the same file accordingly.
- [x] 2.3 In the per-method response handling (added in §3), classify `reqwest::Error::is_timeout()` as `Timeout`, connect/socket errors as `Unreachable`, then map 404 → `NotFound`, 503 → `ServiceUnavailable`, other non-2xx → `Server { status, body }`.

## 3. Implement struct methods mirroring the five endpoints (mac-studio)

- [x] 3.1 `pub async fn start_chime(&self, wav_file: &str) -> Result<ChimeStartResponse, SatelliteError>` — POST `/chime/start` with `RequestBuilder::timeout(Duration::from_secs(70))` override; preserve the dry-run short-circuit returning `ChimeStartResponse { completed: true, interrupted: false, played_ms: 0 }`.
- [x] 3.2 `pub async fn stop_chime(&self) -> Result<(), SatelliteError>` — POST `/chime/stop`, default 5s timeout, dry-run returns `Ok(())`.
- [x] 3.3 `pub async fn duck(&self, delta_db: u32) -> Result<bool, SatelliteError>` — POST `/chime/duck`, default 5s timeout, dry-run returns `Ok(false)`; parse JSON `ducked` field.
- [x] 3.4 `pub async fn restore(&self) -> Result<bool, SatelliteError>` — POST `/chime/restore`, default 5s timeout, dry-run returns `Ok(false)`; parse JSON `restored` field.
- [x] 3.5 `pub async fn play_canned(&self, phrase_id: &str) -> Result<(), SatelliteError>` — POST `/play-canned/<id>`, default 5s timeout, dry-run returns `Ok(())`. 202 → `Ok(())`, 404 → `Err(NotFound)`, 503 → `Err(ServiceUnavailable)`, other → `Err(Server)`. (No more `PlayCannedOutcome` — see design §1.)

## 4. Wire `SatelliteClient` onto `ServerState` (mac-studio)

- [x] 4.1 Add `pub satellite_client: Arc<crate::satellite_client::SatelliteClient>` to `ServerState` in `crates/radiobox-orchestrator/src/server.rs:29`.
- [x] 4.2 In `ServerState` construction, build the client via `SatelliteClient::new(&cfg)` and wrap in `Arc::new(...)` (mirror the `WeatherClient`/`BridgeClient`/`SpotifyClient` lines around `server.rs:37-53`).
- [x] 4.3 Update any test helpers that construct a `ServerState` to either build a real `SatelliteClient::with_base_url("http://127.0.0.1:1".into())` (for dead-loopback tests) or inject a per-test in-process server URL.

## 5. Migrate call sites (mac-studio)

- [x] 5.1 `src/chime.rs:65` — replace `crate::satellite_client::chime_restore(&self.config)` with `self.satellite_client.restore()` (the `Chime` struct will need to hold its own `Arc<SatelliteClient>` instead of, or alongside, `&Config` — pass it in at construction time from `ServerState`).
- [x] 5.2 `src/chime.rs:108` — replace `satellite_client::chime_stop(&self.config)` with `self.satellite_client.stop_chime()`.
- [x] 5.3 `src/chime.rs:122` — replace `satellite_client::chime_start(&self.config, &self.config.chime_file)` with `self.satellite_client.start_chime(&self.config.chime_file)`.
- [x] 5.4 `src/confirmation.rs:40-52` — replace the `PlayCannedOutcome` `match` with a `match` on `Result<(), SatelliteError>`; move the `Instant::now()` timing measurement into the caller so `play_canned` no longer returns `duration_ms`. The `tracing::info!` shape should match what's there today.
- [x] 5.5 `src/http/listening.rs:34` — replace `crate::satellite_client::chime_duck(state.config.as_ref(), 20)` with `state.satellite_client.duck(20)`.
- [x] 5.6 `src/http/listen.rs:195` — replace `crate::satellite_client::play_canned(…)` with `state.satellite_client.play_canned(…)`; collapse the `PlayCannedOutcome::NotAvailable` arm into matching on `Err(SatelliteError::NotFound | ServiceUnavailable)`.
- [x] 5.7 Delete the five free functions (`chime_start`, `chime_stop`, `chime_duck`, `chime_restore`, `play_canned`) and the `PlayCannedOutcome` enum from `satellite_client.rs`. Delete the now-unused `CHIME_REQUEST_TIMEOUT` const if the value has moved to `start_chime`.

## 6. Tests (mac-studio)

- [x] 6.1 Add a `tests` module in `satellite_client.rs` modelled on `weather_client::tests::spawn_open_meteo` — spin an in-process axum server, return its URL, hand it to `SatelliteClient::with_base_url`. Cover one happy-path per endpoint and one error-classification path per new `SatelliteError` variant.
- [x] 6.2 Update `chime::tests::silence_calls_satellite_chime_stop_when_active` (`chime.rs:348`) and `restore_after_listen_calls_satellite_chime_restore_when_active` (`chime.rs:435`) plus the matching skip-case test to inject a real `SatelliteClient` against an in-process server (drop any bespoke mock-recording scaffolding if present). _Done via the new `make_coord(sat_url, res_url)` helper; existing stub axum servers are reused as-is._
- [x] 6.3 Update any confirmation-path tests that asserted `PlayCannedOutcome::NotAvailable { reason: "unknown_canned_id" }` or `… "manifest_empty"` to assert `Err(SatelliteError::NotFound { … })` and `Err(SatelliteError::ServiceUnavailable { … })` respectively. _No such tests existed — `confirmation::tests` assert on `TtsDiagnostic.voice` and Piper-call counts, not on the satellite outcome variant, so they pass unchanged._
- [x] 6.4 Run `cargo test -p radiobox-orchestrator` and confirm the whole suite passes. _652 tests pass, 0 failures, 6 ignored (4 pre-existing real-time tests + 2 new ones below)._

## 6.5 Critic-driven follow-ups (post-review, 2026-05-22)

A `critic` agent review surfaced three should-address items and two worth-considering items. Resolutions:

- [x] 6.5.1 **Strict 202 for `play_canned`.** Critic flagged that `if status == ACCEPTED || status.is_success()` accepted any 2xx, contradicting tasks.md §3.5 ("202 → `Ok(())`") and silently widening from the prior `== ACCEPTED` strict check. Tightened to `if status == reqwest::StatusCode::ACCEPTED` only; non-202 2xx now fall through to `Server` error.
- [x] 6.5.2 **`Timeout` variant test.** Critic flagged that the new `SatelliteError::Timeout` variant had no test, contradicting task 6.1's "one error-classification path per new `SatelliteError` variant". Added `hanging_server_yields_timeout_error` (server accepts TCP, never replies; client's 5s default fires). Marked `#[ignore]` because it sleeps 5s — mirrors `weather_client::tests::fetch_errors_within_3_5_seconds_when_server_hangs`. Passes on `cargo test -- --ignored`.
- [x] 6.5.3 **Preserve silent fallthrough for `boop` 404/503.** Critic flagged that `http/listen.rs:195` would now emit `warn!` for `Err(NotFound)`/`Err(ServiceUnavailable)` where it previously swallowed `Ok(PlayCannedOutcome::NotAvailable)` silently — a log-observable change the proposal said wouldn't happen. Added a dedicated arm at that call site that matches `Err(NotFound | ServiceUnavailable)` and logs at `debug!` instead of `warn!`, preserving the prior silent-at-warn-level behaviour while keeping the diagnostic visible to operators on demand. Transport errors still surface at `warn!`.
- [x] 6.5.4 **70s `start_chime` override regression guard.** Critic noted no test verified the per-request 70s timeout actually overrides the 5s client default. Added `start_chime_70s_timeout_override_survives_client_default` (stub sleeps 6s, must complete cleanly). Marked `#[ignore]` because it sleeps 6s.
- [x] 6.5.5 **`listen_window` dead-port footgun comment.** Added a comment in `listen_window.rs::make_window` explaining that the dead-port satellite URL (`127.0.0.1:1`) is only safe because no current test exercises a chime path that would POST to the satellite, and pointing future authors at the `with_base_url` injection pattern instead.

## 7. Verification & regression checks

- [x] 7.1 `cargo clippy -p radiobox-orchestrator --all-targets -- -D warnings` — clean. _Pre-existing baseline failure in `radiobox-asr-client/build.rs:13` (deprecated `tonic_build::Builder::compile`) is unchanged on `main`; no new lints introduced in any file touched by this change. Verified by stashing the diff and re-running clippy._
- [x] 7.2 Smoke-deploy to UTM via `make deploy-utm` and exercise: (a) wake → listen → chime ducks → speaks → restores; (b) timer fire → chime starts → expires cleanly; (c) one canned-confirm phrase (should use satellite path), one non-canned phrase (should fall back to Piper). Confirm no behavioural regression vs. current main. _Passed on UTM (second run, 2026-05-22) — wake→listen→Radio 4 live played clean, no SatelliteError in orchestrator journal._
- [x] 7.3 Run `make test-local` to confirm the local test suite is still green. _Passed alongside 7.2._
- [x] 7.4 Update `.scratch/orchestrator-satellite-client-as-struct/README.md` Status from `needs-triage` to `done` (or delete the file) once this change is archived.
