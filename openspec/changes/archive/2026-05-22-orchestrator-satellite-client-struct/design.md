## Context

`crates/radiobox-orchestrator/src/satellite_client.rs` is the only HTTP egress in the orchestrator that's still written as a bag of free functions. `WeatherClient`, `BridgeClient` (WhatsApp), and `SpotifyClient` are all struct-shaped on `ServerState`. The satellite client is older and predates that pattern.

Current shape:

- Five `pub async fn` calls — `chime_start`, `chime_stop`, `chime_duck`, `chime_restore`, `play_canned`.
- Each takes `&Config` and reads `cfg.satellite_url` / `cfg.dry_run`.
- Each instantiates `reqwest::Client::builder().timeout(...).build()` per call: no connection pool, fresh TCP+H1/H2 handshake every time.
- Timeouts are inconsistent — 70s for `chime_start` (deliberate, padded above the satellite-side 60s auto-silence), 5s for `chime_stop`, 2s for everything else. The chime-start value is legitimately distinct; the rest only differ by accident.
- All non-2xx responses collapse into `SatelliteError::HttpError { status, body }`. `play_canned` is the only call that pre-extracts 404 (→ `PlayCannedOutcome::NotAvailable { reason: "unknown_canned_id" }`) and 503 (→ `… "manifest_empty"`); for chime calls, "satellite is down" and "satellite returned 500" are indistinguishable in the error type.

Call sites (verified 2026-05-22):

- `src/chime.rs:65` — `chime_restore`
- `src/chime.rs:108` — `chime_stop`
- `src/chime.rs:122` — `chime_start`
- `src/confirmation.rs:40` — `play_canned` (with the `PlayCannedOutcome` discrimination)
- `src/http/listening.rs:34` — `chime_duck`
- `src/http/listen.rs:195` — `play_canned`

All four already have an `Arc<ServerState>` in scope, so the migration from `crate::satellite_client::foo(&state.config, …)` to `state.satellite_client.foo(…)` is mechanical.

Existing test scaffolding to look at:

- `weather_client::tests` (lines 199–415 of `weather_client.rs`) — pattern for spawning an in-process axum server and pointing the client at it via `with_base_url`. This is the model the new `SatelliteClient` tests should follow.
- `chime::tests::*` (around `chime.rs:348` and `:435`) — currently assert satellite calls fired by inspecting recorded HTTP traffic. Should become simpler once `SatelliteClient` is injectable.

## Goals / Non-Goals

**Goals:**

- One `SatelliteClient` struct in `crates/radiobox-orchestrator/src/satellite_client.rs` that owns a single pooled `reqwest::Client` and the satellite base URL. Mounted on `ServerState` as `Arc<SatelliteClient>`, constructed in `ServerState::new` (or its equivalent) from `cfg.satellite_url`.
- Per-endpoint timeouts expressed as constants on the client (or method-local overrides via `RequestBuilder::timeout`), not as ad-hoc `Client::builder().timeout(...)` invocations. Default request timeout stays at 5s; `start_chime` keeps its 70s override; `play_canned`/`duck`/`restore`/`stop_chime` all use the 5s default.
- `SatelliteError` distinguishes the cases callers actually want to discriminate:
  - `Unreachable(String)` — connect refused, DNS, socket error (kept).
  - `Timeout` — request timed out after the configured budget (new — split off from `Unreachable` so chime tests can assert it).
  - `NotFound { body }` — HTTP 404 (new — covers the canned-id case, no longer needs an out-of-band `PlayCannedOutcome::NotAvailable` enum).
  - `ServiceUnavailable { body }` — HTTP 503 (new — covers `manifest_empty`).
  - `Server { status, body }` — any other non-2xx, including 5xx (replaces the catch-all `HttpError`).
  - `BadResponse(String)` — JSON decode failure (kept).
- `PlayCannedOutcome` either (a) goes away in favour of `Result<(), SatelliteError>` where the caller matches on `NotFound`/`ServiceUnavailable`, or (b) becomes a thin convenience wrapper over the same. The chosen direction is decided below.
- `chime::tests::*` and `confirmation` tests use an injected client (real `SatelliteClient` with `with_base_url("http://127.0.0.1:<port>")`) pointed at an in-process axum server, mirroring `weather_client::tests`.

**Non-Goals:**

- No change to the satellite's HTTP surface, response bodies, status codes, or timeouts. This is one-sided: Rust only.
- No new trait abstraction for "satellite-like things". The struct is the seam; a trait can come later if a second backend ever shows up. (Mirrors what `WeatherClient` does — no `trait Weather`.)
- No retry/backoff logic. Today there's none, and the chime/canned flows are interactive (user is waiting) — silently retrying would hide failures.
- No metrics or tracing additions beyond what's already there. Out of scope.
- No `dry_run` semantics change — the new methods preserve today's "if `cfg.dry_run`, short-circuit to a success-ish stub" branches. (Could be moved to a `DryRunSatelliteClient` later; not now — keep the diff small.)

## Decisions

### 1. Replace `PlayCannedOutcome` with `Result<(), SatelliteError>`

Today `play_canned` returns `Result<PlayCannedOutcome, SatelliteError>` where `PlayCannedOutcome` is one of `Dispatched { duration_ms } | NotAvailable { reason }`. With the new error variants, the `NotAvailable` arm collapses naturally into `Err(SatelliteError::NotFound { … })` and `Err(SatelliteError::ServiceUnavailable { … })`. Callers do a `match` on the error type instead of a `match` on the success type.

`duration_ms` is currently computed inside `play_canned` and read by `confirmation.rs:41` for the `tracing::info!` line. Move the timing measurement to the caller (`Instant::now()` around the `.play_canned(…)` call), so the client signature stays `Result<(), SatelliteError>` — measuring RPC time is the caller's concern, not the client's.

**Alternative considered:** keep `PlayCannedOutcome` and just rename `NotAvailable { reason: &'static str }` to be backed by the new `SatelliteError` variants. Rejected — two parallel discriminations of the same HTTP status is exactly the kind of duplication the refactor is trying to eliminate.

**Why now:** `confirmation.rs` is the only consumer of `PlayCannedOutcome::NotAvailable`. The Pi-deploy contract isn't observable here; nothing downstream cares whether the orchestrator surfaces this as `Result::Ok(NotAvailable)` or `Result::Err(NotFound)`. Memory says no backwards-compat shims pre-production — cut cleanly.

### 2. One `reqwest::Client`, per-request timeout overrides

The satellite is reached over loopback to a same-host container — no TLS handshake to amortise — but we still get one TCP+H2 connection rather than one-per-call, and we get a single configuration surface for connect timeouts, idle-pool size, etc. Cost is trivial (a few lines).

Per-request timeouts use `RequestBuilder::timeout(...)`. `start_chime` overrides to 70s; everything else inherits the 5s `Client`-level default. The 70s comment from `satellite_client.rs:14-18` ("pad by ~5s so we never time out BEFORE the satellite's own auto-silence fires") moves to the `start_chime` method, where the override lives.

**Alternative considered:** two `reqwest::Client`s — one for `start_chime` with a 70s timeout, one for everything else with a 5s timeout. Rejected — `RequestBuilder::timeout` is the idiomatic way to do this in `reqwest`, and we only want one pool.

### 3. Mount as `Arc<SatelliteClient>` on `ServerState`

Mirrors `weather_client: Arc<WeatherClient>`, `whatsapp_client: Arc<BridgeClient>`, `spotify_client: Arc<SpotifyClient>` (`src/server.rs:29-53`). `SatelliteClient` itself holds an `Arc<reqwest::Client>` internally (which is what `reqwest::Client` does anyway — it's already `Arc`-ed under the hood) and a `String` base URL.

Callers go from:

```rust
crate::satellite_client::chime_stop(state.config.as_ref()).await
```

to:

```rust
state.satellite_client.stop_chime().await
```

The `state.config.as_ref()` argument disappears entirely — the URL is baked into the client at construction time.

**Alternative considered:** put the client on a sub-struct (e.g. group all the audio-related clients under a `SatelliteHandles` struct). Rejected — premature grouping. `ServerState` flat is fine until there's a second satellite-shaped backend.

### 4. Test injection via `SatelliteClient::with_base_url(String)`

Two constructors:

- `SatelliteClient::new(cfg: &Config) -> Result<Self, …>` — production path, reads `cfg.satellite_url`.
- `SatelliteClient::with_base_url(base_url: String) -> Result<Self, …>` — test path, takes the URL directly. Tests spin an in-process axum server (the `weather_client::tests::spawn_open_meteo` pattern is the template) and hand its `http://127.0.0.1:<port>` URL to `with_base_url`.

For `dry_run` mode, the cleanest split is to keep the `if cfg.dry_run` short-circuit branches in the methods themselves and store `dry_run: bool` on the struct — so the struct stays self-contained and tests don't need to fake `Config`. The struct gains:

```rust
pub struct SatelliteClient {
    http: reqwest::Client,
    base_url: String,
    dry_run: bool,
}
```

`new(cfg)` reads `cfg.dry_run`; `with_base_url(url)` defaults `dry_run` to `false` (tests want real round-trips against the in-process server).

**Alternative considered:** introduce a `trait Satellite` and a `MockSatellite` for tests. Rejected — `WeatherClient` doesn't have one, and the `with_base_url` + in-process axum pattern has been good enough for every other HTTP client in this crate. Adding a trait now would be speculation on a second implementation that doesn't exist.

### 5. Method names match what the *caller* says, not the HTTP path

The free functions are named after the HTTP route (`chime_start`, `play_canned`). The new struct methods name the thing the orchestrator is *doing* (`start_chime`, `play_canned`). This is a minor English-order swap (`start_chime` reads naturally as `state.satellite.start_chime()`); `play_canned` already reads correctly so it stays as-is. `duck`/`restore`/`stop_chime` follow the same naming style as `start_chime`.

## Risks / Trade-offs

- **Risk:** `chime::tests::*` or `confirmation` tests rely on the exact `SatelliteError::HttpError { status, body }` shape and will fail to compile after the variant split. → **Mitigation:** the refactor updates these tests in lockstep. Test assertions move from "got an `HttpError` with status 404" to "got `SatelliteError::NotFound { … }`" — strictly more readable. Tracked as task 6 in `tasks.md`.

- **Risk:** Removing `PlayCannedOutcome` is a breaking change to the `satellite_client.rs` public API and to `confirmation.rs:41-52`. → **Mitigation:** there are no consumers outside this crate (`satellite_client` is only `pub mod` for internal use; nothing in `crates/` or `resolver/` imports it). The two call sites are updated atomically. Memory `feedback_no_backward_compat` applies — no shim.

- **Risk:** Moving the `duration_ms` measurement out of `play_canned` and into the caller could drift between sites — `http/listen.rs:195` might forget to log the timing that `confirmation.rs:41` logs today. → **Mitigation:** both call sites are inspected as part of task 5; if both want the same `tracing::info!` line, it's a 3-line helper in `confirmation.rs` (the current home of the log) that wraps the call. Don't pre-emptively build the helper if only one site needs it.

- **Trade-off:** Per-request `timeout()` is less type-safe than two separate clients — nothing stops a future contributor from forgetting to set the 70s override on `start_chime`. → **Mitigation:** the only long-timeout call is `start_chime`, it lives inside the struct, and the comment that's currently on `CHIME_REQUEST_TIMEOUT` moves with it. A grep for `Duration::from_secs(70)` in `satellite_client.rs` will still find it.

- **Trade-off:** `SatelliteError` grows from 3 variants to 6. → Worth it — every new variant maps to a behavioural distinction a caller already wants to make (or has had to fake via `PlayCannedOutcome`).

- **Risk (low):** Connection pooling could in theory hold an idle TCP connection to a satellite that has been restarted, causing the next call to fail with `Unreachable` instead of transparently reconnecting. → **Mitigation:** `reqwest`'s default pool already handles half-open detection. The satellite is on the same Quadlet host; if it restarts, the next request reconnects. If this turns out to be a problem in practice we'd add a 1-retry policy — out of scope for this change.
