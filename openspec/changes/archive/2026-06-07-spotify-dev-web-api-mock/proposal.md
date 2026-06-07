## Why

A Spotify account is **single-stream**. The dev VM (UTM) and the production Pi both
authenticate against the same kitchen Spotify account: each runs a real `librespot`
Connect receiver, and each orchestrator drives playback through the Spotify Web API.
When UTM is up and its orchestrator transfers playback (e.g. while iterating on the
Spotify skill), Spotify moves the active stream onto UTM's `Radiobox` device and the
Pi gets bumped — surfacing **"Cannot reach Spotify right now"** in the kitchen. Two
devices both named `Radiobox` on one account also make the orchestrator's
device-by-name lookup ambiguous.

We do not want to pay for a second Spotify Premium account, but we still need to
exercise the full Spotify path on UTM — skill routing, structured search, device
lookup, transfer/play, and now-playing — without ever touching the kitchen account.

This is Phase 2 work. It is orchestrator + dev-deployment only: no satellite, resolver,
VPN, or content tiers are involved, and the production playback contract is unchanged.

## What Changes

- The orchestrator's Spotify Web API base URLs (`accounts.spotify.com` and
  `api.spotify.com`) become **configurable via env**, defaulting to the real Spotify
  endpoints. The Pi is unaffected.
- A new **dev-only mock Spotify Web API** ships as a second binary in the existing
  orchestrator image and runs as a **UTM-only Quadlet container**. It serves canned,
  structurally-valid responses for exactly the endpoints `SpotifyClient` uses: token
  refresh, device list, search, transfer/play/pause/resume/next/previous/seek, and
  currently-playing. It keeps a tiny in-memory "now playing" so a play → what's-playing
  loop is coherent.
- On **UTM**, the orchestrator is pointed at the mock and given a dummy, non-degraded
  token; the **real `librespot` container is no longer deployed**, so nothing on the dev
  VM authenticates against — or contends for — the kitchen Spotify account.
- On the **Pi**, nothing changes: real `librespot`, real Spotify endpoints, real token.

**Limitation (stated explicitly):** the mock produces **no audio**. UTM verifies Spotify
routing/logic/contract; audible Spotify playback is verified on the Pi.

## Capabilities

### New Capabilities

- `spotify-dev-mock`: the dev VM exercising the orchestrator's Spotify Web API client
  against a local mock that returns valid-shaped canned responses; the configurable
  Web API base URLs (defaulting to real Spotify); and the guarantee that the dev VM
  never contacts the real Spotify account.

### Modified Capabilities

- None. The `spotify-playback` contract (intent parsing, search-query construction,
  device targeting, play-body shapes) is unchanged — the mock is exercised through the
  same `SpotifyClient` code, only the base URLs differ.

## Impact

- **Targets:** dev VM (UTM) only at runtime; the orchestrator code is shared but
  behaviour on the Pi is unchanged (defaults preserve real Spotify).
- **Code:** `crates/radiobox-orchestrator` — new `mock-spotify` binary; `SpotifyClient`
  reads `RADIOBOX_SPOTIFY_ACCOUNTS_BASE` / `RADIOBOX_SPOTIFY_API_BASE` (default to the
  real constants). `Containerfile` builds and copies the new binary.
- **Config:** new `radiobox-spotify-mock.container` gated on `spotify_mock_enabled`
  (default `false`; `true` on `laptop_vms`); `librespot_enabled` (default `true`;
  `false` on `laptop_vms`). UTM `orchestrator.env` points the two base URLs at the mock;
  `env_rendering` writes a dummy non-degraded token on `laptop_vms`.
- **Deployment:** adds a Quadlet `.container` (UTM) and conditionally removes the
  `librespot` unit on UTM — a **structural** change, so `make test-from-scratch-deployment`
  is required per the repo's testing policy.
