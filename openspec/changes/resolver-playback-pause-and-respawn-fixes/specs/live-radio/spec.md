## ADDED Requirements

### Requirement: A paused live-radio session stays silent through stall recovery

While a session is paused (by the user, or by the orchestrator's pause for the listen window on every wake), stall recovery SHALL NOT start audible playback. That includes the case where a stall episode is in progress and a respawn is booked or owed. A `/pause` that arrives while a backoff respawn is booked SHALL take effect: `/pause` and `/state` report `paused`. A later `/unpause` SHALL resume the same content without a new `/play`. The stall episode's `consecutive` count and 10-minute ceiling SHALL be kept across the pause, as for a pause of a playing stream.

#### Scenario: A wake during a booked backoff respawn pauses it

- **WHEN** a stall episode is in progress and a backoff respawn is booked (`/state` reports `loading`)
- **AND** the resolver receives `/pause` (for example the orchestrator's listen-window pause on a wake)
- **THEN** `/pause` and `/state` report `paused`
- **AND** no audio starts while the session stays paused, including when the booked respawn's backoff step elapses
- **AND** a later `/unpause` resumes the same station without a new `/play`
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept

#### Scenario: mpv exits or ends while paused inside a stall episode

- **WHEN** a stall episode is in progress
- **AND** the stream is paused
- **AND** mpv exits, goes idle, or reaches end of stream
- **THEN** no respawn starts audible playback while the session stays paused
- **AND** `/state` keeps reporting `paused`
- **AND** a later `/unpause` respawns and resumes the same content
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept

### Requirement: A resolver-initiated mpv replacement is not a failed recovery attempt

When the resolver itself kills mpv in order to replace it (a zone switch, a live-shim swap, a rewind or back-to-live seek, or a watchdog respawn), the killed process's exit SHALL NOT count as a failed stall-recovery attempt. It SHALL NOT book a backoff respawn or advance the stall episode's `consecutive` count.

#### Scenario: A zone switch during a stall episode replaces mpv once

- **WHEN** a stall episode is in progress
- **AND** the user switches the content zone, so the resolver kills mpv and respawns it on the new zone
- **THEN** exactly one replacement mpv runs on the new zone
- **AND** no backoff respawn is booked by the killed mpv's exit
- **AND** the episode's `consecutive` count is not advanced by the switch
