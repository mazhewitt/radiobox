# Orchestrator: turn satellite_client into a proper client struct

Status: needs-triage
Reported: 2026-05-21
Reporter: mazda (via improve-codebase-architecture review)

## What's there now

`src/satellite_client.rs` exports five free functions —
`chime_start`, `chime_stop`, `chime_duck`, `chime_restore`,
`play_canned` — each of which:

- Builds its own `reqwest::Client` with its own timeout (2s / 5s /
  CHIME_REQUEST_TIMEOUT — inconsistent across calls).
- Constructs the URL from scratch.
- Wraps non-2xx responses into a single `SatelliteError::HttpError
  (status, body)` variant — "satellite is down" and "this canned id
  doesn't exist" are indistinguishable.

No connection pooling — each call opens a fresh TCP + HTTP/2
handshake. Compare to `src/weather_client.rs` (`WeatherClient`
struct) and `src/whatsapp.rs` (`BridgeClient` struct) — those reuse
the client.

## Why this is friction

- The seam is shallow: a `pub fn` namespace, not an interface that
  can be substituted in tests. `chime::tests::*` end up either
  spinning a mock HTTP server or skipping the satellite calls.
- Error classification is lost: chime tests can't assert "the
  satellite was unreachable" vs "the satellite returned 404 for
  this canned id" — the variant is the same.
- Inconsistent timeouts are a latent bug surface; nothing makes
  them visible.

## Proposed shape

A `SatelliteClient` struct holding one `reqwest::Client` and a base
URL, with methods per endpoint:

```rust
pub struct SatelliteClient { http: reqwest::Client, base_url: Url }

impl SatelliteClient {
    pub async fn start_chime(&self) -> Result<(), SatelliteError>;
    pub async fn stop_chime(&self) -> Result<(), SatelliteError>;
    pub async fn duck(&self, db: f32) -> Result<(), SatelliteError>;
    pub async fn restore(&self) -> Result<(), SatelliteError>;
    pub async fn play_canned(&self, id: &str)
        -> Result<PlayCannedOutcome, SatelliteError>;
}
```

`SatelliteError` gets distinct variants: `Unreachable`, `NotFound`,
`Server { status, body }`, `Timeout`.

Lives on `ServerState` as `Arc<SatelliteClient>` (parallel to
`whatsapp_client`, `weather_client`, `spotify_client`).

## Why this matters for adding skills

A new skill that wants to play canned audio or interact with the
satellite (e.g. a "doorbell" skill, a "knock-knock" prompt) gets a
proper adapter to stub in tests, not a free-function namespace.

## Tests that should survive the refactor

- `chime::tests::*` — these probably get easier (substitutable
  client), not harder.
- Any existing `satellite_client` unit tests.

## Low risk

Pure orchestrator-side refactor — the satellite's HTTP surface is
unchanged. Quickest of the four candidates from the architectural
review.
