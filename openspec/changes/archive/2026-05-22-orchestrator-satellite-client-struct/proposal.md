## Why

The orchestrator talks to the satellite container via five free functions in `satellite_client.rs` (`chime_start`, `chime_stop`, `chime_duck`, `chime_restore`, `play_canned`). Each call builds its own `reqwest::Client` (no pooling, inconsistent 2s / 5s / 70s timeouts), formats the URL by hand, and collapses all non-2xx responses into a single `SatelliteError::HttpError { status, body }` variant. That last point is the bite: chime / canned-confirm tests can't tell "satellite is unreachable" apart from "this canned id doesn't exist", and new skills that want to dispatch a canned WAV or duck the chime have no substitutable seam to stub.

This is a Phase 3 cleanup — the satellite HTTP surface is stable, the orchestrator container ships it, and the other in-orchestrator HTTP clients (`WeatherClient`, `BridgeClient` for WhatsApp, `SpotifyClient`) are already struct-shaped on `ServerState`. The satellite client is the odd one out.

## What Changes

- Introduce `SatelliteClient` struct (one pooled `reqwest::Client`, base URL, single source of truth for per-endpoint timeouts) with methods replacing the five free functions: `start_chime`, `stop_chime`, `duck`, `restore`, `play_canned`.
- Refine `SatelliteError`: split today's single `HttpError` into `Unreachable` (connect/timeout, already exists), `NotFound` (404 — caller-actionable, e.g. canned-id fallback to Piper), `ServiceUnavailable` (503 — caller-actionable, e.g. empty manifest), `Server { status, body }` (5xx etc.), `Timeout` (separate from connect failure), and keep `BadResponse` for parse failures.
- Mount the client on `ServerState` as `Arc<SatelliteClient>`, mirroring `whatsapp_client`, `weather_client`, `spotify_client`. Existing call sites (`chime.rs`, `confirmation.rs`, `http/listening.rs`, `http/listen.rs`) switch from `crate::satellite_client::foo(state.config.as_ref(), …)` to `state.satellite_client.foo(…)`.
- Delete the free functions and the per-call `reqwest::Client::builder()` blocks. The 70s `/chime/start` timeout is preserved as a per-request override (it's a deliberately long block waiting for the satellite-side auto-silence); the other 2s/5s timeouts collapse into one consistent default.
- Tests that previously had to spin a mock HTTP server to exercise the chime/confirm paths can stub `SatelliteClient` directly via a trait or a constructor that takes an injected base URL (mirroring `WeatherClient::with_base_url`).

No change to the satellite's HTTP surface, no change to behaviour observable from outside the orchestrator process.

## Capabilities

### New Capabilities

(none — purely internal orchestrator refactor)

### Modified Capabilities

(none — the satellite HTTP contract, chime/duck/restore semantics, canned-confirm fallback behaviour, and timer-fire flow are all spec-level unchanged. This change only rearranges the Rust code that calls them.)

## Impact

- **Code**: `crates/radiobox-orchestrator/src/satellite_client.rs` rewritten as a struct; `server.rs` (`ServerState`) gains an `Arc<SatelliteClient>` field and constructs it at startup from `cfg.satellite_url`; call sites updated in `chime.rs`, `confirmation.rs`, `http/listening.rs`, `http/listen.rs`. No new crate dependencies.
- **APIs**: No external API change. The satellite's HTTP endpoints (`/chime/start`, `/chime/stop`, `/chime/duck`, `/chime/restore`, `/play-canned/<id>`) are unchanged.
- **Tests**: `chime::tests::*` and confirmation tests can drop their mock-server scaffolding in favour of an injected client. No new test infrastructure required — reuse the `with_base_url` pattern from `WeatherClient`.
- **Specs**: None modified. The capabilities that *reference* the satellite (voice-timers, audio-duck-on-wake, spoken-response, wake-word-loop) describe user-visible behaviour, which is preserved bit-for-bit.
- **Deployment targets**: None affected. Pure orchestrator-side refactor; no Quadlet, Ansible, or satellite changes. Lands inside the existing orchestrator container.
- **Risk**: Low. Quickest of the four candidates from the 2026-05-21 architectural review. The seam being changed is internal to a single Rust crate.
