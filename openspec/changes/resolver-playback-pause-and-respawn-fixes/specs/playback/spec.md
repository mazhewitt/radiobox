## ADDED Requirements

### Requirement: A stream swap keeps a paused session paused

When the resolver replaces mpv to swap a live-radio stream (a rewind from the master live URL onto the shim, a "back to live" or forward seek from the shim onto the master URL, or the end-of-stream retry on the shim), the replacement SHALL keep the session's pause state. A swap seek on a paused session therefore behaves like an in-stream seek: mpv moves to the target and stays paused. For a paused session, `/seek` SHALL respond once the replacement has loaded, paused, at the target, instead of once mpv reaches `playing` as the "Resolver exposes POST /seek for absolute and live-rewind seeking" requirement describes for a playing session. A `/unpause` sent straight after that response SHALL resume the replacement, even if it has not finished loading.

#### Scenario: A paused rewind from live swaps to the shim and stays paused

- **WHEN** live radio is paused on BBC's master live URL
- **AND** a client POSTs `{ "position_s": 600, "mode": "relative_back_from_live" }` to `/seek`
- **THEN** the resolver restarts mpv on the shim URL at the seek target, and it stays paused
- **AND** the response is a success with `swapped: true`, and `/state` reports `paused`
- **AND** a `/unpause` sent straight after the response resumes playback from the seek target

#### Scenario: A paused back-to-live swaps to the master URL and stays paused

- **WHEN** live radio is paused on the shim URL after a rewind
- **AND** a client POSTs `{ "mode": "live_edge" }` to `/seek`
- **THEN** the resolver restarts mpv on BBC's master live URL, and it stays paused
- **AND** a later `/unpause` resumes playback at the live edge

### Requirement: A voice seek ends with playback playing

A successful BBC seek through `playback_control` SHALL end with the content playing, whether or not it was paused before, and whether or not the seek swapped streams. The seeks covered are `seek_relative`, `back_to_live` and `restart`. After the resolver reports the seek succeeded, the orchestrator SHALL record that BBC is playing and SHALL send the resolver's existing `/unpause`. A seek that is refused or fails (nothing playing, out of the rewind buffer, already at the live edge, a resolver error) SHALL NOT send `/unpause` and SHALL NOT change the playback intent. The resolver's HTTP contract is unchanged.

#### Scenario: Rewinding a paused episode by voice resumes it

- **WHEN** a BBC episode has been paused by the user
- **AND** the user says "rewind 5 minutes"
- **THEN** the resolver seeks the episode back 5 minutes
- **AND** the orchestrator then sends `/unpause`, so the episode plays from the new position

#### Scenario: An in-stream voice seek during the listen window ends playing

- **WHEN** a BBC episode is playing, and the wake has paused it for the listen window
- **AND** the user says "go back 30 seconds"
- **THEN** the resolver seeks within the stream, which keeps mpv paused
- **AND** the orchestrator sends `/unpause` after the seek, so the episode is playing when the turn ends

#### Scenario: Back to live from a paused rewind ends playing

- **WHEN** live radio has been rewound onto the shim URL and then paused
- **AND** the user says "back to live"
- **THEN** the resolver swaps to BBC's master live URL and the replacement stays paused
- **AND** the orchestrator then sends `/unpause`, so live audio plays

#### Scenario: A refused seek does not resume

- **WHEN** a BBC episode has been paused by the user
- **AND** the user asks for a seek the resolver refuses (for example a rewind past the start of the rewind buffer on live radio)
- **THEN** the orchestrator does NOT send `/unpause`
- **AND** the content stays paused
