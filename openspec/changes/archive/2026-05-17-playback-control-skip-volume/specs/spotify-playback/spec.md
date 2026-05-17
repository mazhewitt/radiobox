## ADDED Requirements

### Requirement: Spotify next and previous on the named Connect device

The orchestrator's Spotify Web API client SHALL expose `next()` and `previous()` methods that POST to `/v1/me/player/next` and `/v1/me/player/previous` respectively, targeting the resolved `device_id` of the named librespot device (`"Radiobox"` by default). Both methods SHALL look up the device by name immediately before the call, mirroring the pattern used by `play()` and `pause()`.

When the Spotify Web API returns success (HTTP 2xx with empty body), the orchestrator SHALL return `{ ok: true, result: { action: "next"|"previous", provider: "spotify" } }`. When the API returns 404 (no active device or no session), the orchestrator SHALL return `{ ok: false, error: { kind: "spotify_no_active_session", message: "nothing's playing on Spotify" } }`.

#### Scenario: Skip succeeds against a live Spotify session

- **WHEN** the Spotify Web API client is authorised
- **AND** the named device "Radiobox" is the active Spotify device with a track playing
- **AND** the orchestrator calls `SpotifyClient::next()`
- **THEN** the client POSTs `/v1/me/player/next?device_id=<resolved_id>` with no body
- **AND** the response is HTTP 204
- **AND** `next()` returns `Ok(())`

#### Scenario: Previous succeeds against a live Spotify session

- **WHEN** the Spotify Web API client is authorised
- **AND** the named device is the active Spotify device
- **AND** the orchestrator calls `SpotifyClient::previous()`
- **THEN** the client POSTs `/v1/me/player/previous?device_id=<resolved_id>`
- **AND** `previous()` returns `Ok(())`

#### Scenario: Skip with no active session surfaces a typed error

- **WHEN** the Spotify Web API client is authorised
- **AND** no Spotify session is active (idle device or device not found)
- **AND** the orchestrator calls `SpotifyClient::next()`
- **THEN** the Web API returns HTTP 404
- **AND** `next()` returns `Err(SpotifyError::NoActiveSession)`
- **AND** the orchestrator surfaces a spoken "nothing's playing on Spotify" via the envelope's `confirmation` field

### Requirement: Spotify restart-track via seek to position 0

The orchestrator's Spotify Web API client SHALL expose a `restart_track()` (or `seek_to_zero()`) method that PUTs to `/v1/me/player/seek?position_ms=0&device_id=<resolved_id>`. This is the only Spotify seek surface for this slice; arbitrary seeks are out of scope.

When the Spotify Web API returns success (HTTP 2xx), `restart_track()` SHALL return `Ok(())`. When the API returns 404 (no active session), it SHALL return `Err(SpotifyError::NoActiveSession)`. The orchestrator SHALL surface a spoken "nothing's playing on Spotify" via the envelope's `confirmation` field on `NoActiveSession`.

#### Scenario: Restart succeeds against an active Spotify track

- **WHEN** the Spotify Web API client is authorised
- **AND** the named device is the active Spotify device with a track playing at any position > 0
- **AND** the orchestrator calls `SpotifyClient::restart_track()`
- **THEN** the client PUTs `/v1/me/player/seek?position_ms=0&device_id=<resolved_id>` with no body
- **AND** the response is HTTP 204
- **AND** `restart_track()` returns `Ok(())`

#### Scenario: Restart with no active session surfaces a typed error

- **WHEN** no Spotify session is active
- **AND** the orchestrator calls `SpotifyClient::restart_track()`
- **THEN** the Web API returns HTTP 404
- **AND** `restart_track()` returns `Err(SpotifyError::NoActiveSession)`
- **AND** the orchestrator surfaces a spoken "nothing's playing on Spotify"

### Requirement: librespot initial volume is pinned at 100 on the kitchen Pi

The kitchen Pi deployment SHALL pin `librespot_initial_volume: "100"` in [deploy/ansible/inventory/host_vars/radiobox-pi.yml](../../../deploy/ansible/inventory/host_vars/radiobox-pi.yml). The group_vars/all.yml default of `"75"` remains in place for UTM/dev hosts where SPL calibration has not been performed.

This pins librespot's Connect-protocol internal volume at 100% on container startup. Spotify's `--enable-volume-normalisation` (already on, basic method, -14 LUFS target) limits PCM peaks to ≤ -1 dBFS, so librespot at 100 is pass-through (not amplification) and the DAC sees a sub-clip signal — no clipping risk.

The orchestrator SHALL NOT call any Spotify Web API volume endpoint from the voice path. Voice "louder" / "quieter" routes to host ALSA via the resolver `/volume/host` endpoint for both providers (see the playback spec's "playback_control routes by current_provider" requirement).

Drift from the pinned value is accepted: if a family member nudges the Spotify mobile app's volume slider during a session, the Connect protocol pushes the new value to librespot and the orchestrator does not write it back. Recovery is via voice "louder" through host ALSA, which raises the perceived loudness without arguing with the Connect protocol.

#### Scenario: librespot starts at volume 100 on the Pi

- **WHEN** the radiobox-librespot Quadlet container is started on the kitchen Pi
- **THEN** the librespot process is invoked with `--initial-volume 100`
- **AND** the value of `librespot_initial_volume` rendered into the container template comes from `deploy/ansible/inventory/host_vars/radiobox-pi.yml`

#### Scenario: Spotify mobile-app slider drift is accepted

- **WHEN** librespot is at internal volume 100
- **AND** a family member drags the Spotify mobile app volume slider down to 70 during playback
- **AND** an MCP client POSTs `{ "action": "volume_up" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call any Spotify Web API volume endpoint
- **AND** the orchestrator does NOT reset librespot's internal volume to 100
- **AND** the orchestrator POSTs `{ "delta_percent": 10 }` to the resolver's `/volume/host`
- **AND** the host ALSA Master is raised by 10%, making everything in the room louder
