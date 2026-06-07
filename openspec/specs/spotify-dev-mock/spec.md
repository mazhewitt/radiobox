# spotify-dev-mock Specification

## Purpose
TBD - created by archiving change spotify-dev-web-api-mock. Update Purpose after archive.
## Requirements
### Requirement: Spotify Web API base URLs are configurable

The orchestrator SHALL allow the Spotify accounts and Web API base URLs to be
overridden by configuration, defaulting to the real Spotify endpoints
(`https://accounts.spotify.com` and `https://api.spotify.com`) when unset. Overriding
the bases SHALL change only where requests are sent — the request methods, paths,
bodies, and response handling SHALL be identical to the real-Spotify path.

#### Scenario: Production default targets real Spotify

- **WHEN** the orchestrator boots with the Spotify base-URL configuration unset
- **THEN** the Spotify client issues token, search, device, and playback requests to
  `https://accounts.spotify.com` and `https://api.spotify.com`

#### Scenario: Configured bases redirect every Spotify request

- **WHEN** the orchestrator boots with the accounts and Web API base URLs set to a
  local mock
- **THEN** every Spotify token refresh, search, device-lookup, transfer, play, pause,
  resume, skip, seek, and currently-playing request is sent to the mock
- **AND** the request shapes are unchanged from the real-Spotify path

### Requirement: The dev VM exercises Spotify against a local mock

On the dev VM, the orchestrator's Spotify client SHALL be able to complete the full
play path — token refresh, structured search, device-by-name lookup, transfer, and
play — against a local mock Web API, returning success, without contacting real
Spotify. The dev VM SHALL be provisioned with a non-degraded token so the client
attempts the flow rather than short-circuiting to its degraded state.

#### Scenario: Voice-style play succeeds on the dev VM with no real Spotify

- **WHEN** a `play_spotify` request is dispatched on the dev VM with the mock enabled
- **THEN** the orchestrator searches, finds the `Radiobox` device, transfers, and plays
  against the mock
- **AND** returns a successful result
- **AND** no request reaches `api.spotify.com` or `accounts.spotify.com`

#### Scenario: What's-playing reflects the last mocked play

- **WHEN** a play has been dispatched against the mock
- **AND** the orchestrator is then asked what is currently playing
- **THEN** the mock reports the most recently played item

### Requirement: The mock serves the client's required endpoints with valid shapes

The mock SHALL serve every endpoint the orchestrator's Spotify client invokes —
token refresh, device list, search, transfer, play, pause, resume, next, previous,
seek, and currently-playing — with response bodies whose structure matches what the
client parses. The device list SHALL include a device named `Radiobox` so the
orchestrator's device-by-name lookup resolves. Search SHALL return non-empty results
for the track, album, artist, playlist, and show selection paths.

#### Scenario: Device lookup resolves against the mock

- **WHEN** the orchestrator looks up the playback device by name against the mock
- **THEN** the mock returns a device named `Radiobox`
- **AND** the lookup succeeds

#### Scenario: Each search selection path resolves to a pick

- **WHEN** the orchestrator searches the mock for a track, album, artist, playlist, or
  show query
- **THEN** the corresponding result bucket is non-empty
- **AND** the client resolves a single pick rather than an empty outcome

### Requirement: The dev VM does not contend for the real Spotify account

The dev VM SHALL NOT run a real Spotify Connect receiver, so it can neither
authenticate against nor steal the active playback stream from the production
device's Spotify account. Disabling the receiver on the dev VM SHALL NOT remove the
Spotify skill or the `play_spotify` tool — only real audio output is absent.

#### Scenario: Dev VM has no real Connect receiver

- **WHEN** the dev VM stack is deployed with the mock enabled
- **THEN** no real `librespot` Spotify Connect receiver is deployed on the dev VM
- **AND** the production device's Spotify stream is unaffected by activity on the dev VM

#### Scenario: Production deployment is unchanged

- **WHEN** the production stack is deployed
- **THEN** the real `librespot` receiver is present
- **AND** the mock Web API is not deployed
- **AND** the Spotify base URLs default to real Spotify

