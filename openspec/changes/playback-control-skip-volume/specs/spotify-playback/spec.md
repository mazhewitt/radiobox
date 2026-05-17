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

### Requirement: Spotify volume on the named Connect device

The orchestrator's Spotify Web API client SHALL expose a `set_volume(percent: u8)` method that PUTs to `/v1/me/player/volume?volume_percent=<n>&device_id=<resolved_id>`, where `<n>` is clamped to `[0, 100]`. The orchestrator SHALL read the current volume from `GET /v1/me/player` immediately before computing the new target value (read-modify-write).

The Spotify volume path is the only volume-control path used when `current_provider == Spotify`; the resolver's host ALSA mixer endpoint SHALL NOT be called on the Spotify branch.

#### Scenario: Volume up reads then writes Spotify volume

- **WHEN** the Spotify Web API client is authorised
- **AND** `GET /v1/me/player` returns `device.volume_percent == 40`
- **AND** the orchestrator calls `SpotifyClient::set_volume(50)`
- **THEN** the client PUTs `/v1/me/player/volume?volume_percent=50&device_id=<resolved_id>`
- **AND** `set_volume(50)` returns `Ok(50)`

#### Scenario: set_volume clamps inputs above 100

- **WHEN** the orchestrator calls `SpotifyClient::set_volume(120)`
- **THEN** the client PUTs `volume_percent=100`
- **AND** `set_volume` returns `Ok(100)`

#### Scenario: set_volume clamps inputs below 0

- **WHEN** the orchestrator calls `SpotifyClient::set_volume(-5)` (or the orchestrator computes a negative target)
- **THEN** the client PUTs `volume_percent=0`
- **AND** `set_volume` returns `Ok(0)`

#### Scenario: volume_up/down with no active Spotify session returns a spoken refusal

When `get_playback_state()` returns `Ok(None)` (HTTP 204 from Spotify, no active session), the orchestrator SHALL return a spoken refusal "nothing's playing on Spotify" rather than calling `set_volume`. Rationale: while `set_volume` can technically be called on a paused device, the user's intent of "louder" is anchored to what is playing. With no active session, the orchestrator has no meaningful target volume to step from and should not guess at an absolute starting point.
