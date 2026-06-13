## MODIFIED Requirements

### Requirement: Spotify Connect device is addressed by name on every play

The Spotify client SHALL look up the librespot device by `name == "Radiobox"` via `GET /v1/me/player/devices` immediately before each `play_spotify` invocation. It SHALL NOT cache a `device_id` between invocations. The client SHALL always issue `PUT /v1/me/player` with `{ "device_ids": ["<id>"], "play": false }` against the resolved device id before `PUT /v1/me/player/play`, regardless of the device list's reported `is_active`. The `is_active`-skips-transfer optimisation is removed because Spotify's `is_active` flag can drift from reality in multi-device households (a recently-paused phone can leave the Radiobox device reported as active while playback would route elsewhere).

When a **user-initiated** `play_spotify` finds no device named `Radiobox` in `GET /v1/me/player/devices`, the orchestrator SHALL attempt a reclaim of the kitchen Connect device (per the `spotify-speaker-reclaim` capability) and, if `Radiobox` re-registers within the reclaim timeout, retry the play exactly once. The spoken error "The kitchen speaker isn't online for Spotify." SHALL be the terminal fallback, emitted only when the device is still absent after the reclaim attempt. Background audio-ducking `pause`/`unpause` calls SHALL NOT trigger reclaim and SHALL remain best-effort.

#### Scenario: Device lookup precedes every play

- **WHEN** the orchestrator dispatches `play_spotify(query)`
- **THEN** the Spotify client calls `GET /v1/me/player/devices` first
- **AND** picks the device whose `name == "Radiobox"`
- **AND** uses the returned `device_id` only for the play call about to follow
- **AND** discards the `device_id` after the play call completes

#### Scenario: Transfer always precedes play, regardless of reported is_active

- **WHEN** the orchestrator dispatches `play_spotify(query)`
- **AND** the Radiobox device is present in `/v1/me/player/devices`
- **THEN** the client issues `PUT /v1/me/player` with `{ "device_ids": ["<id>"], "play": false }` against the resolved device id
- **AND** then issues `PUT /v1/me/player/play` with the chosen `context_uri` (or `uris`) and the same `device_id`
- **AND** the transfer call is issued whether the device reports `is_active = true` or `is_active = false`

#### Scenario: Forced-focus on another device still routes playback to Radiobox

- **GIVEN** the user's phone has Spotify open and is the most recently focused Connect device
- **AND** the Radiobox device is present in `/v1/me/player/devices`
- **WHEN** the orchestrator dispatches `play_spotify("the killers")`
- **THEN** the transfer call lands focus on the Radiobox device before the play call
- **AND** playback routes through the kitchen librespot container, not the phone

#### Scenario: Device hijacked — reclaim restores it and the play retries

- **WHEN** the orchestrator dispatches a user-initiated `play_spotify(query)`
- **AND** `GET /v1/me/player/devices` does not include a device named "Radiobox" (taken over by another account)
- **THEN** the orchestrator triggers a reclaim and waits for `Radiobox` to re-register within the reclaim timeout
- **AND** on reappearance, retries the play once, transferring to and starting playback on `Radiobox`
- **AND** no spoken error is produced

#### Scenario: Device not found and reclaim fails returns a spoken error

- **WHEN** a user-initiated `play_spotify` finds no device named "Radiobox" in `GET /v1/me/player/devices`
- **AND** a reclaim attempt does not restore `Radiobox` within the timeout
- **THEN** the orchestrator returns a spoken response: "The kitchen speaker isn't online for Spotify."
- **AND** no `PUT /v1/me/player/play` request is issued
- **AND** no `PUT /v1/me/player` transfer request is issued
