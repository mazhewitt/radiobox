## 1. Configurable Web API base URLs (mac-studio)

- [x] 1.1 In `spotify/mod.rs`, read `RADIOBOX_SPOTIFY_ACCOUNTS_BASE` /
      `RADIOBOX_SPOTIFY_API_BASE` in the constructor, defaulting to the existing
      `ACCOUNTS_DEFAULT` / `API_DEFAULT` constants
- [x] 1.2 Unit test: env unset → real defaults; env set → overridden bases (assert on
      the constructed client's fields). Keep the `#[cfg(test)]` `with_endpoints` hook
      for the existing wiremock tests
- [x] 1.3 Confirm `cargo test -p radiobox-orchestrator spotify` stays green (no
      behaviour change on the default path)

## 2. Mock Spotify Web API binary (mac-studio)

- [x] 2.1 Add `[[bin]] mock-spotify` (`src/bin/mock_spotify.rs`); axum server binding a
      configurable `--listen` / `MOCK_SPOTIFY_LISTEN` (default `127.0.0.1:8899`)
- [x] 2.2 Implement `POST /api/token` → echoed-refresh access-token JSON
- [x] 2.3 Implement `GET /v1/me/player/devices` → one `Radiobox` Speaker device
- [x] 2.4 Implement `GET /v1/search` → non-empty tracks/artists/albums/playlists/shows
      buckets, item name echoes `q`, one `spotify`-owned playlist
- [x] 2.5 Implement `PUT /v1/me/player`, `/play`, `/pause`, `/seek`, `POST /next`,
      `/previous` → `204`; record context/uris from play/transfer into in-memory state
- [x] 2.6 Implement `GET /v1/me/player/currently-playing` → last recorded track (200) or
      `204` when idle
- [x] 2.7 Tests: drive the real `SpotifyClient` (env seam pointed at a spawned mock
      binary) through search → device lookup → play → currently-playing and assert
      a non-degraded success for track / album / playlist / artist / show queries

## 3. Image packaging (vm)

- [x] 3.1 `Containerfile`: build `--bin mock-spotify` (alongside `radiobox`) and `COPY`
      it to `/usr/local/bin/mock-spotify`
- [x] 3.2 Confirm the dependency-stub build stage still resolves (`fn main(){}` stub
      already covers the orchestrator crate)

## 4. Quadlet unit + inventory wiring (vm)

- [x] 4.1 New `radiobox-spotify-mock.container.j2` — `Image=localhost/radiobox-orchestrator:{{ orchestrator_image_tag }}`,
      `Network=host`, `PodmanArgs=--replace --entrypoint=/usr/local/bin/mock-spotify`,
      listening on the mock port; install task gated on `spotify_mock_enabled`
- [x] 4.2 Gate `radiobox-librespot` install on `librespot_enabled`; add a cleanup task
      that stops + removes the unit (and the kitchen-paired cache volume) when disabled
      — mirror the existing `audio_tee_enabled` enable/cleanup pattern
- [x] 4.3 `group_vars/all.yml`: `spotify_mock_enabled: false`, `librespot_enabled: true`
- [x] 4.4 `group_vars/laptop_vms.yml`: `spotify_mock_enabled: true`,
      `librespot_enabled: false`, mock port
- [x] 4.5 `orchestrator.env.j2`: render `RADIOBOX_SPOTIFY_ACCOUNTS_BASE` /
      `RADIOBOX_SPOTIFY_API_BASE` only when the mock is enabled (else omit → real
      Spotify); point both at the mock URL on UTM

## 5. Dev token on UTM (vm)

- [x] 5.1 In `env_rendering`, write a real-looking dummy `spotify-token.json` on
      `laptop_vms` (non-degraded) instead of the `{}` placeholder; keep `{}` on the Pi

## 6. Documentation

- [x] 6.1 `deploy/utm/README.md`: replace the "pair librespot to the kitchen account"
      section with the mock model — UTM uses the mock, no real Spotify, no audio; real
      Spotify is Pi-only. Note `make spotify-auth` is a Pi-only step

## 7. Validation

- [x] 7.1 `make test-local` green; `cargo clippy` clean on the new bin + seam
      (clippy clean on `mock_spotify.rs` + seam + e2e test; workspace `cargo test`
      green except two pre-existing wall-clock-dependent `weather` bias tests that
      this change does not touch — `weather.rs` is not in the changeset)
- [x] 7.2 `make test-from-scratch-deployment` (structural: new `.container` + librespot
      gated out). Passed on a fresh Lima VM (bootstrap ok=163/0; verify failed=0, all
      probes green). Surfaced + fixed a required follow-on in `roles/verification`: the
      hard "librespot active" assertion and the static `guarded_units` storm-guard list
      assumed librespot is always present — now gated on `librespot_enabled`, with a
      parallel `spotify_mock_enabled` active-check and a per-host `guarded_units` list
      (validated live against UTM too).
- [x] 7.3 Deploy to UTM: assert `radiobox-librespot` is NOT present, `radiobox-spotify-mock`
      is running, orchestrator env points at the mock, and a `play_spotify` POST returns
      `{ok:true}` with the search→transfer→play flow in the journal.
      Verified on 192.168.64.5: deploy healthy (5 services); only `radiobox-spotify-mock`
      Quadlet present (no librespot unit/container); env has both bases = http://127.0.0.1:8899;
      dummy non-degraded token written; `play_spotify` → `{ok:true, context_uri:"spotify:artist:mockartist",
      device_name:"Radiobox", state:"playing"}`. Cleared a residual `failed` librespot unit
      state (host had previously run it) and added a `reset-failed` cleanup task to make the
      disable path leave a clean state.
- [x] 7.4 Confirm the Pi is untouched: no mock unit, real `librespot` present, bases
      default to real Spotify (inventory diff review — no Pi redeploy required).
      Verified: neither `group_vars/pi.yml` nor `host_vars` override `librespot_enabled`
      (→ true, librespot installed) or `spotify_mock_enabled` (→ false, mock not
      installed; cleanup tasks no-op), and the env block is `{% if spotify_mock_enabled %}`
      so the bases stay unset → real Spotify.
