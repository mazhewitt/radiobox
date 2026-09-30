## ADDED Requirements

### Requirement: A stream swap keeps a paused session paused

When the resolver replaces mpv to swap a live-radio stream (a rewind from the master live URL onto the shim, a "back to live" or forward seek from the shim onto the master URL, the end-of-stream retry on the shim, or the automatic swap back to the master URL near the snapshot edge when a `/pause` lands before it), the replacement SHALL keep the session's pause state. A swap seek on a paused session therefore behaves like an in-stream seek: mpv moves to the target and stays paused. For a paused session, `/seek` SHALL respond once the replacement has loaded, paused, at the target, instead of once mpv reaches `playing` as the "Resolver exposes POST /seek for absolute and live-rewind seeking" requirement describes for a playing session; the wait is bounded, and a replacement still loading at the bound is answered anyway. A `/unpause` sent straight after that response SHALL resume the replacement, even if it has not finished loading.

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

#### Scenario: The end-of-stream retry on a paused shim keeps it paused

- **WHEN** live radio is paused on the shim URL near the end of its snapshot
- **AND** mpv reports the end of the stream
- **THEN** the resolver restarts mpv on BBC's master live URL, and it stays paused
- **AND** `/state` reports `paused`, and a later `/unpause` resumes playback at the live edge

### Requirement: A voice seek ends with playback playing

A successful seek through the voice skills (`playback_control`: `seek_relative`, `back_to_live`, `restart`) SHALL end with the content playing on the current provider, BBC or Spotify, whether or not it was paused before and whether or not the seek swapped streams. After the seek succeeds, the orchestrator SHALL record that the current provider is playing and SHALL resume it through the same provider-aware path the end of a listen window uses: the Spotify Web API resume for Spotify, the resolver's existing `/unpause` otherwise. A seek that is refused or fails (nothing playing, out of the rewind buffer, already at the live edge, a resolver or Spotify error) SHALL NOT resume and SHALL NOT change the playback intent. A turn superseded by a newer wake (a barge-in during the seek) SHALL NOT record playing or resume: the newer wake has paused playback for its own capture, and its listen window resumes when it ends. When the seek lands on on-demand content while a stall's recovery respawn is booked or held by the wake's pause (mpv gone), the resolver SHALL start that respawn at the seek target rather than at the stall point. Seeks through the MCP playback tools SHALL NOT resume: they move the position and leave pause and a user stop as they were. The resolver's HTTP contract is unchanged.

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

#### Scenario: A voice seek that lands after a new wake leaves the new wake's pause

- **WHEN** a BBC episode is playing, the wake has paused it, and the user says "go back 30 seconds"
- **AND** the user wakes the box again before the seek returns
- **THEN** the orchestrator does NOT send `/unpause` after the seek, so the episode stays paused while the new command is captured
- **AND** the new wake's listen window sends `/unpause` when it ends

#### Scenario: A voice rewind while a stall's recovery respawn is held plays from the new position

- **WHEN** a BBC episode stalled, its mpv exited, and the recovery respawn is booked
- **AND** the wake's `/pause` holds that respawn and the user says "go back 30 seconds"
- **THEN** the resolver accepts the seek and moves the held respawn's start 30 seconds back
- **AND** the orchestrator's `/unpause` after the seek runs the respawn, so the episode plays from 30 seconds before the stall point

#### Scenario: Back to live from a paused rewind ends playing

- **WHEN** live radio has been rewound onto the shim URL and then paused
- **AND** the user says "back to live"
- **THEN** the resolver swaps to BBC's master live URL and the replacement stays paused
- **AND** the orchestrator then sends `/unpause`, so live audio plays

#### Scenario: A voice seek on Spotify during the listen window ends playing

- **WHEN** Spotify is playing, and the wake has paused it for the listen window
- **AND** the user says "go back 30 seconds"
- **THEN** the orchestrator seeks Spotify and then resumes it through the Spotify Web API
- **AND** Spotify is playing when the turn ends, and the resolver receives no `/unpause`

#### Scenario: A refused seek does not resume

- **WHEN** a BBC episode has been paused by the user
- **AND** the user asks for a seek the resolver refuses (for example a rewind past the start of the rewind buffer on live radio)
- **THEN** the orchestrator does NOT send `/unpause`
- **AND** the content stays paused

#### Scenario: An MCP seek leaves pause alone

- **WHEN** a BBC episode has been paused by the user
- **AND** an MCP client seeks it through the playback tools
- **THEN** the resolver seeks the episode and it stays paused
- **AND** the orchestrator sends no `/unpause` and the user stop is kept
