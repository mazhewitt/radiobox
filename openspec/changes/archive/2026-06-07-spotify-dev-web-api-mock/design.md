# Design

Affected: `crates/radiobox-orchestrator` (new `mock-spotify` bin + `SpotifyClient`
seam + `Containerfile`), `deploy/ansible` (Quadlet unit + inventory + env). No new
external dependencies — the mock reuses `axum`, `serde_json`, and `tokio` already in
the orchestrator crate.

## D1 — Package the mock as a second binary in the orchestrator image

The mock is a small `axum` service. Rather than a new image, add a `mock-spotify`
binary to the orchestrator crate (`src/bin/mock_spotify.rs`, a `[[bin]]` in
`Cargo.toml`) and build + copy it in the existing `Containerfile` alongside `radiobox`.
The UTM Quadlet runs the **same orchestrator image** with `--entrypoint` overridden to
`/usr/local/bin/mock-spotify`.

- **Why not a separate crate/image:** the mock's response bodies must match the shapes
  `SpotifyClient` parses (search buckets, device list, currently-playing). Keeping it in
  the orchestrator crate lets it borrow those shapes (or share fixtures) and rebuild on
  the same cache key. A separate image doubles build/transfer cost for a dev-only tool.
- **Why a separate container (not an in-process side route on the orchestrator):**
  pointing `api_base` at a sibling URL is the whole point — it exercises the real HTTP
  client, 401-retry, and refresh paths. A separate process is the honest seam and keeps
  the mock trivially disableable on the Pi (the unit simply isn't installed).

## D2 — Configurable Web API base URLs (the seam)

`SpotifyClient` already carries `accounts_base` / `api_base` fields, currently only
settable via a `#[cfg(test)]` `with_endpoints` hook. Make the constructor read env:

- `RADIOBOX_SPOTIFY_ACCOUNTS_BASE` → defaults to `https://accounts.spotify.com`
- `RADIOBOX_SPOTIFY_API_BASE` → defaults to `https://api.spotify.com`

Unset (the Pi) → identical to today. The `#[cfg(test)]` `with_endpoints` hook stays for
the wiremock unit tests. This is the only production-code change to the Spotify client,
and it is contract-preserving.

## D3 — Dev token on UTM

`SpotifyClient::from_token_file` parses the on-disk token; the `{}` placeholder is
"malformed" → the client is **degraded** and never even attempts a refresh, so
`play_spotify` would short-circuit to "not authorised" before reaching the mock.

On `laptop_vms`, `env_rendering` therefore writes a **real-looking dummy token**
(`refresh_token`, `client_id`, `scopes`, `obtained_at`) instead of `{}`. The mock's
`/api/token` accepts any refresh_token and echoes it back (no rotation), so the dummy
keeps working across refreshes. On the Pi the placeholder behaviour is unchanged (the
real token is scp'd over it by `make spotify-auth`).

## D4 — Mock fidelity

The mock serves only what `SpotifyClient` calls, with valid shapes:

| Method + path | Response |
|---|---|
| `POST /api/token` | `200 {access_token, refresh_token (echoed), expires_in:3600, token_type:"Bearer"}` |
| `GET /v1/me/player/devices` | `200 {devices:[{id:"radiobox-mock", name:"Radiobox", is_active:true, type:"Speaker"}]}` |
| `GET /v1/search` | `200` with non-empty `tracks/artists/albums/playlists/shows` buckets; item `name` echoes the query `q`; one playlist owned by `spotify` so the playlist + fallback paths resolve |
| `PUT /v1/me/player` (transfer) | `204` — records the requested device + context as "now playing" |
| `PUT /v1/me/player/play` | `204` — records context/uris from the body as "now playing" |
| `PUT /v1/me/player/pause`, `/play` (resume), `PUT /v1/me/player/seek`, `POST /v1/me/player/next`, `/previous` | `204` |
| `GET /v1/me/player/currently-playing` | `200` with the last recorded track, or `204` when nothing has played |

The device name **`Radiobox`** matches the orchestrator's hardcoded `DEVICE_NAME`, so
`lookup_device_by_name` succeeds unchanged. A small `Mutex<Option<NowPlaying>>` backs
the play → currently-playing coherence; that is the only state.

## D5 — UTM does not run real librespot; no audio

The real `librespot` container is gated **off** on UTM (`librespot_enabled: false`).
This is the actual fix for the stolen stream: with no real receiver logged into the
kitchen account, the dev VM cannot contend for it. The mock replaces the *Web API*, not
the *audio receiver*, so **UTM produces no Spotify audio** — `play_spotify` returns
`{ok:true}` and the journal shows the full search→transfer→play flow, but nothing is
audible. Audible Spotify is a Pi-only verification. This is acceptable: UTM exists for
wake/routing/contract regression, and the audio sink path is already Pi-specific
(`plug_C50` / audio-tee).

## D6 — Rejected alternatives

- **Second Premium account (DevRadiobox):** fully isolates dev, but costs money and
  still requires per-host pairing + dev-app user allowlisting. Rejected on cost.
- **Just disable librespot on UTM, no mock:** stops the stream-stealing but leaves the
  Spotify path untestable on UTM (degraded token → "not authorised"). The user wants to
  keep exercising the path. Rejected as insufficient.
- **In-process mock branch inside `SpotifyClient`:** pollutes production code with mock
  conditionals on every method and skips the real HTTP/refresh code. Rejected; the
  external mock server tests more of the real client.
